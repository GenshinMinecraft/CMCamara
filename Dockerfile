# syntax=docker/dockerfile:1

# CMCamara runtime image.
# Expects prebuilt Linux binaries in bin/cmcamara-amd64 and bin/cmcamara-arm64
# (the release workflow populates bin/ from the Linux build artifacts; to build
# locally, extract the release archives as bin/cmcamara-<arch> first).
# Based on Ubuntu 24.04 to match the glibc/OpenSSL versions of the released
# Linux binaries, and includes FFmpeg for the RTMP/RTSP gateway.

FROM ubuntu:24.04 AS runtime

LABEL org.opencontainers.image.title="CMCamara"
LABEL org.opencontainers.image.description="Local proxy and management server for CM/YDKJ cameras"
LABEL org.opencontainers.image.source="https://github.com/GenshinMinecraft/CMCamara"

RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates ffmpeg libssl3t64 tzdata \
    && rm -rf /var/lib/apt/lists/*

ARG TARGETARCH
COPY bin/cmcamara-${TARGETARCH} /usr/local/bin/cmcamara
COPY docker/entrypoint.sh /usr/local/bin/cmcamara-entrypoint
RUN chmod 0755 /usr/local/bin/cmcamara /usr/local/bin/cmcamara-entrypoint \
    && mkdir -p /config

VOLUME ["/config"]
EXPOSE 9092 1935 8554

ENTRYPOINT ["cmcamara-entrypoint"]
