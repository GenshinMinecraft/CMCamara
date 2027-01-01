use bytes::{Bytes, BytesMut};

pub const TS_PACKET_SIZE: usize = 188;
const MAX_PES_SCAN_BYTES: usize = 4 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VideoCodec {
    Hevc,
    H264,
    Unknown,
}

impl VideoCodec {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Hevc => "hevc",
            Self::H264 => "h264",
            Self::Unknown => "unknown",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum EmittedPackets {
    None,
    Append(Vec<Bytes>),
    Reset(Vec<Bytes>),
}

pub fn find_ts_sync_offset(buffer: &[u8]) -> Option<usize> {
    if buffer.len() < TS_PACKET_SIZE * 2 {
        return None;
    }
    let scan_length = TS_PACKET_SIZE.min(buffer.len());
    for offset in 0..scan_length {
        if buffer[offset] != 0x47 {
            continue;
        }
        let mut valid = true;
        let mut position = offset + TS_PACKET_SIZE;
        while position < buffer.len() {
            if buffer[position] != 0x47 {
                valid = false;
                break;
            }
            position += TS_PACKET_SIZE;
        }
        if valid {
            return Some(offset);
        }
    }
    None
}

pub struct TsChunker {
    carry: Vec<u8>,
}

impl Default for TsChunker {
    fn default() -> Self {
        Self::new()
    }
}

impl TsChunker {
    pub fn new() -> Self {
        Self {
            carry: Vec::with_capacity(TS_PACKET_SIZE * 4),
        }
    }

    pub fn feed(&mut self, chunk: &[u8]) -> Vec<Bytes> {
        if chunk.is_empty() {
            return Vec::new();
        }
        self.carry.extend_from_slice(chunk);
        let mut packets = Vec::new();
        loop {
            if self.carry.len() < TS_PACKET_SIZE * 2 {
                break;
            }
            let Some(offset) = find_ts_sync_offset(&self.carry) else {
                let keep = TS_PACKET_SIZE - 1;
                if self.carry.len() > keep {
                    let remove = self.carry.len() - keep;
                    self.carry.drain(..remove);
                }
                break;
            };
            if offset > 0 {
                self.carry.drain(..offset);
            }
            while self.carry.len() >= TS_PACKET_SIZE && self.carry[0] == 0x47 {
                if self.carry.len() >= TS_PACKET_SIZE * 2 && self.carry[TS_PACKET_SIZE] != 0x47 {
                    self.carry.drain(..1);
                    break;
                }
                let packet: [u8; TS_PACKET_SIZE] = self.carry[..TS_PACKET_SIZE]
                    .try_into()
                    .expect("slice length checked");
                packets.push(Bytes::copy_from_slice(&packet));
                self.carry.drain(..TS_PACKET_SIZE);
            }
        }
        packets
    }
}

pub fn ts_packet_payload(packet: &[u8]) -> Option<&[u8]> {
    if packet.len() != TS_PACKET_SIZE || packet[0] != 0x47 {
        return None;
    }
    let adaptation_control = (packet[3] >> 4) & 0x03;
    if adaptation_control & 0x01 == 0 {
        return None;
    }
    let mut offset = 4;
    if adaptation_control & 0x02 != 0 {
        let length = usize::from(packet[4]);
        offset += 1 + length;
    }
    (offset < TS_PACKET_SIZE).then(|| &packet[offset..])
}

pub fn parse_pat_pid(packet: &[u8]) -> Option<u16> {
    let payload = ts_packet_payload(packet)?;
    if payload.len() < 9 {
        return None;
    }
    let pointer = usize::from(payload[0]);
    let section = payload.get(1 + pointer..)?;
    if section.len() < 9 || section[0] != 0x00 {
        return None;
    }
    let section_length = (usize::from(section[1] & 0x0f) << 8) | usize::from(section[2]);
    let end = section.len().min((3 + section_length).saturating_sub(4));
    let mut offset = 8;
    while offset + 4 <= end {
        let program_number = (usize::from(section[offset]) << 8) | usize::from(section[offset + 1]);
        let pid = (u16::from(section[offset + 2] & 0x1f) << 8) | u16::from(section[offset + 3]);
        if program_number != 0 {
            return Some(pid);
        }
        offset += 4;
    }
    None
}

pub fn parse_pmt_video(packet: &[u8]) -> Option<(u16, VideoCodec)> {
    let payload = ts_packet_payload(packet)?;
    if payload.len() < 13 {
        return None;
    }
    let pointer = usize::from(payload[0]);
    let section = payload.get(1 + pointer..)?;
    if section.len() < 13 || section[0] != 0x02 {
        return None;
    }
    let section_length = (usize::from(section[1] & 0x0f) << 8) | usize::from(section[2]);
    let program_info_length = (usize::from(section[10] & 0x0f) << 8) | usize::from(section[11]);
    let end = section.len().min((3 + section_length).saturating_sub(4));
    let mut offset = 12 + program_info_length;
    while offset + 5 <= end {
        let stream_type = section[offset];
        let pid = (u16::from(section[offset + 1] & 0x1f) << 8) | u16::from(section[offset + 2]);
        let info_length =
            (usize::from(section[offset + 3] & 0x0f) << 8) | usize::from(section[offset + 4]);
        let codec = match stream_type {
            0x24 => Some(VideoCodec::Hevc),
            0x1b => Some(VideoCodec::H264),
            _ => None,
        };
        if let Some(codec) = codec {
            return Some((pid, codec));
        }
        offset += 5 + info_length;
    }
    None
}

pub fn is_video_keyframe(data: &[u8], codec: VideoCodec) -> bool {
    let mut offset = 0;
    while offset + 3 < data.len() {
        let start_code_length =
            if data[offset] == 0 && data[offset + 1] == 0 && data[offset + 2] == 1 {
                3
            } else if data[offset] == 0
                && data[offset + 1] == 0
                && data[offset + 2] == 0
                && data[offset + 3] == 1
            {
                4
            } else {
                0
            };
        if start_code_length == 0 {
            offset += 1;
            continue;
        }
        let header_offset = offset + start_code_length;
        if header_offset >= data.len() {
            break;
        }
        let header = data[header_offset];
        let is_keyframe = match codec {
            VideoCodec::Hevc => {
                let nal_type = (header >> 1) & 0x3f;
                (16..=23).contains(&nal_type)
            }
            VideoCodec::H264 => (header & 0x1f) == 5,
            VideoCodec::Unknown => {
                let hevc_type = (header >> 1) & 0x3f;
                (16..=23).contains(&hevc_type) || (header & 0x1f) == 5
            }
        };
        if is_keyframe {
            return true;
        }
        offset = header_offset + 1;
    }
    false
}

pub struct TsSequence {
    pat_packet: Option<Bytes>,
    pmt_packet: Option<Bytes>,
    pmt_pid: Option<u16>,
    video_pid: Option<u16>,
    codec: VideoCodec,
    sequence_ready: bool,
    pending_packets: Vec<Bytes>,
    pending_scan: BytesMut,
    scan_from: usize,
    pending_keyframe: bool,
}

impl Default for TsSequence {
    fn default() -> Self {
        Self::new()
    }
}

impl TsSequence {
    pub fn new() -> Self {
        Self {
            pat_packet: None,
            pmt_packet: None,
            pmt_pid: None,
            video_pid: None,
            codec: VideoCodec::Unknown,
            sequence_ready: false,
            pending_packets: Vec::new(),
            pending_scan: BytesMut::new(),
            scan_from: 0,
            pending_keyframe: false,
        }
    }

    pub fn is_ready(&self) -> bool {
        self.sequence_ready
    }

    pub fn video_pid(&self) -> Option<u16> {
        self.video_pid
    }

    pub fn codec(&self) -> VideoCodec {
        self.codec
    }

    fn flush_pending(&mut self) -> EmittedPackets {
        if self.pending_packets.is_empty() {
            return EmittedPackets::None;
        }
        let packets = std::mem::take(&mut self.pending_packets);
        let keyframe = self.pending_keyframe
            || (!self.pending_scan.is_empty() && is_video_keyframe(&self.pending_scan, self.codec));
        self.pending_scan.clear();
        self.scan_from = 0;
        self.pending_keyframe = false;

        if keyframe {
            if let (Some(pat), Some(pmt)) = (&self.pat_packet, &self.pmt_packet) {
                let mut emitted = Vec::with_capacity(packets.len() + 2);
                emitted.push(pat.clone());
                emitted.push(pmt.clone());
                emitted.extend(packets);
                self.sequence_ready = true;
                return EmittedPackets::Reset(emitted);
            }
            return EmittedPackets::None;
        }
        if self.sequence_ready {
            EmittedPackets::Append(packets)
        } else {
            EmittedPackets::None
        }
    }

    fn reset_pes_scan(&mut self, payload: Option<&[u8]>) {
        self.pending_scan.clear();
        self.scan_from = 0;
        self.pending_keyframe = false;
        if let Some(payload) = payload
            && payload.len() >= 9
            && payload[0] == 0
            && payload[1] == 0
            && payload[2] == 1
            && (payload[3] & 0xf0) == 0xe0
        {
            let elementary_start = 9 + usize::from(payload[8]);
            if elementary_start < payload.len() {
                self.append_scan(&payload[elementary_start..]);
            }
        }
    }

    fn append_scan(&mut self, bytes: &[u8]) {
        if self.pending_keyframe || bytes.is_empty() {
            return;
        }
        let remaining = MAX_PES_SCAN_BYTES.saturating_sub(self.pending_scan.len());
        if remaining == 0 {
            return;
        }
        let accepted = &bytes[..bytes.len().min(remaining)];
        self.pending_scan.extend_from_slice(accepted);
        let new_len = self.pending_scan.len();
        if is_video_keyframe(&self.pending_scan[self.scan_from..new_len], self.codec) {
            self.pending_keyframe = true;
        }
        self.scan_from = new_len.saturating_sub(4);
    }

    pub fn push(&mut self, packet: Bytes) -> EmittedPackets {
        if packet.len() != TS_PACKET_SIZE || packet[0] != 0x47 {
            return EmittedPackets::None;
        }
        let pid = (u16::from(packet[1] & 0x1f) << 8) | u16::from(packet[2]);
        let payload_unit_start = packet[1] & 0x40 != 0;

        if payload_unit_start
            && pid == 0
            && let Some(pmt_pid) = parse_pat_pid(&packet)
        {
            self.pat_packet = Some(packet.clone());
            self.pmt_pid = Some(pmt_pid);
        }
        if payload_unit_start
            && self.pmt_pid == Some(pid)
            && let Some((video_pid, codec)) = parse_pmt_video(&packet)
        {
            self.pmt_packet = Some(packet.clone());
            self.video_pid = Some(video_pid);
            self.codec = codec;
        }

        let is_video = self.video_pid == Some(pid);
        let mut emitted = EmittedPackets::None;

        if is_video && payload_unit_start {
            emitted = self.flush_pending();
            self.pending_packets.push(packet.clone());
            let payload = ts_packet_payload(&packet);
            self.reset_pes_scan(payload);
            return emitted;
        }

        if is_video {
            if !self.pending_packets.is_empty() {
                self.pending_packets.push(packet.clone());
                let payload = ts_packet_payload(&packet);
                if let Some(payload) = payload {
                    self.append_scan(payload);
                }
            } else if self.sequence_ready {
                emitted = EmittedPackets::Append(vec![packet]);
            }
            return emitted;
        }

        if !self.pending_packets.is_empty() {
            self.pending_packets.push(packet);
            return EmittedPackets::None;
        }
        if self.sequence_ready {
            EmittedPackets::Append(vec![packet])
        } else {
            EmittedPackets::None
        }
    }

    pub fn flush_on_end(&mut self) -> EmittedPackets {
        self.flush_pending()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ts_packet(pid: u16, pusi: bool, payload: &[u8]) -> Bytes {
        let mut packet = [0xff_u8; TS_PACKET_SIZE];
        packet[0] = 0x47;
        packet[1] = ((pid >> 8) as u8 & 0x1f) | if pusi { 0x40 } else { 0 };
        packet[2] = pid as u8;
        packet[3] = 0x10;
        packet[4..4 + payload.len()].copy_from_slice(payload);
        Bytes::copy_from_slice(&packet)
    }

    fn pat_packet(pmt_pid: u16) -> Bytes {
        let mut section = vec![0_u8; 16];
        section[0] = 0x00;
        let section_length = 13_u16;
        section[1] = 0xb0 | ((section_length >> 8) as u8 & 0x0f);
        section[2] = section_length as u8;
        section[3] = 0x00;
        section[4] = 0x01;
        section[5] = 0xc1;
        section[6] = 0x00;
        section[7] = 0x00;
        section[8] = 0x00;
        section[9] = 0x01;
        section[10] = 0xe0 | ((pmt_pid >> 8) as u8 & 0x1f);
        section[11] = pmt_pid as u8;
        let mut payload = vec![0_u8];
        payload.extend_from_slice(&section);
        ts_packet(0, true, &payload)
    }

    fn pmt_packet(pmt_pid: u16, video_pid: u16, stream_type: u8) -> Bytes {
        let mut section = vec![0_u8; 21];
        section[0] = 0x02;
        let section_length = 18_u16;
        section[1] = 0xb0 | ((section_length >> 8) as u8 & 0x0f);
        section[2] = section_length as u8;
        section[3] = 0x00;
        section[4] = 0x01;
        section[5] = 0xc1;
        section[6] = 0x00;
        section[7] = 0x00;
        section[10] = 0xf0;
        section[11] = 0x00;
        section[12] = stream_type;
        section[13] = 0xe0 | ((video_pid >> 8) as u8 & 0x1f);
        section[14] = video_pid as u8;
        section[15] = 0xf0;
        section[16] = 0x00;
        let mut payload = vec![0_u8];
        payload.extend_from_slice(&section);
        ts_packet(pmt_pid, true, &payload)
    }

    fn video_packet(video_pid: u16, keyframe: bool, pusi: bool) -> Bytes {
        let nal_type = if keyframe { 19_u8 } else { 1_u8 };
        let mut payload = if pusi {
            let mut value = vec![0, 0, 1, 0xe0, 0, 0, 0, 0, 0];
            value.extend_from_slice(&[0, 0, 0, 1, nal_type << 1, 0x01]);
            value
        } else {
            vec![0, 0, 1, nal_type << 1, 0x01]
        };
        if payload.len() < TS_PACKET_SIZE - 4 {
            payload.resize(TS_PACKET_SIZE - 4, 0xaa);
        }
        ts_packet(video_pid, pusi, &payload)
    }

    #[test]
    fn finds_sync_offset_and_chunks_packets() {
        let packet_a = video_packet(256, false, false);
        let packet_b = video_packet(256, true, true);
        let mut buffer = vec![0xde, 0xad];
        buffer.extend_from_slice(&packet_a);
        buffer.extend_from_slice(&packet_b);
        assert_eq!(find_ts_sync_offset(&buffer), Some(2));
        let mut chunker = TsChunker::new();
        let packets = chunker.feed(&buffer);
        assert_eq!(packets.len(), 2);
        assert_eq!(packets[0].as_ref(), packet_a.as_ref());
        assert_eq!(packets[1].as_ref(), packet_b.as_ref());
    }

    #[test]
    fn parses_pat_and_pmt() {
        let pat = pat_packet(4097);
        assert_eq!(parse_pat_pid(&pat), Some(4097));
        let pmt = pmt_packet(4097, 256, 0x24);
        assert_eq!(parse_pmt_video(&pmt), Some((256, VideoCodec::Hevc)));
    }

    #[test]
    fn waits_for_pat_pmt_and_keyframe_before_emitting() {
        let mut sequence = TsSequence::new();
        assert_eq!(sequence.push(pat_packet(4097)), EmittedPackets::None);
        assert_eq!(
            sequence.push(pmt_packet(4097, 256, 0x24)),
            EmittedPackets::None
        );
        assert_eq!(
            sequence.push(video_packet(256, false, true)),
            EmittedPackets::None
        );
        assert!(!sequence.is_ready());
        assert_eq!(
            sequence.push(video_packet(256, true, true)),
            EmittedPackets::None
        );
        let emitted = sequence.flush_on_end();
        let EmittedPackets::Reset(packets) = emitted else {
            panic!("expected reset emission");
        };
        assert!(packets.len() >= 3);
        assert_eq!(packets[0][0], 0x47);
        assert_eq!(packets[1][0], 0x47);
        assert!(sequence.is_ready());
    }

    #[test]
    fn detects_h264_idr_too() {
        let data = [0, 0, 0, 1, 0x65, 0x88];
        assert!(is_video_keyframe(&data, VideoCodec::H264));
        assert!(!is_video_keyframe(&data, VideoCodec::Hevc));
    }
}
