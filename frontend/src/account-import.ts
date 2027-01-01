/** Quick account import: parse a pasted JSON or key=value dump from the
 * 移动看家 web console, and build the console snippet that produces it. */

import type { AccountCreateRequest } from "./types";

export type AccountImportDraft = Partial<Pick<AccountCreateRequest, "label" | "phone" | "deviceId" | "token" | "cookie">>;

export type AccountImportField = keyof AccountImportDraft;

const FIELD_NAMES: Record<AccountImportField, readonly string[]> = {
  token: ["authorizationtoken", "authtoken", "token"],
  phone: ["phonenumber", "userid", "mobile", "phone"],
  deviceId: ["deviceid"],
  label: ["accountlabel", "accountname", "displayname", "label"],
  cookie: ["cookie"],
};

const FIELD_ORDER: readonly AccountImportField[] = ["token", "phone", "deviceId", "label", "cookie"];

const LIMITS: Record<AccountImportField, number> = {
  token: 8192,
  phone: 64,
  deviceId: 256,
  label: 80,
  cookie: 16384,
};

function normalizeKey(key: string): string {
  return key.toLowerCase().replace(/[^a-z0-9]/g, "");
}

function lookup(): Map<string, AccountImportField> {
  const map = new Map<string, AccountImportField>();
  for (const field of FIELD_ORDER) {
    for (const name of FIELD_NAMES[field]) map.set(name, field);
  }
  return map;
}

function clean(value: unknown): string {
  if (typeof value !== "string" && typeof value !== "number") return "";
  let text = String(value).trim().replace(/^['"]|['"]$/g, "").trim();
  return text;
}

function visit(value: unknown, draft: AccountImportDraft, fields: Map<string, AccountImportField>, depth: number): void {
  if (value === null || value === undefined || depth > 6) return;
  if (typeof value === "string") {
    const trimmed = value.trim();
    if (trimmed.startsWith("{") || trimmed.startsWith("[")) {
      try {
        visit(JSON.parse(trimmed), draft, fields, depth + 1);
      } catch {
        // Not JSON; ignore.
      }
    }
    return;
  }
  if (typeof value !== "object") return;
  for (const [key, nested] of Object.entries(value as Record<string, unknown>)) {
    const field = fields.get(normalizeKey(key));
    if (field && draft[field] === undefined) {
      const cleaned = clean(nested);
      if (cleaned && !trimmedLooksLikeContainer(cleaned)) draft[field] = field === "phone" ? cleaned.replace(/[\s-]/g, "") : cleaned;
    }
    visit(nested, draft, fields, depth + 1);
  }
}

function trimmedLooksLikeContainer(value: string): boolean {
  return value.startsWith("{") || value.startsWith("[");
}

function findPlainField(source: string, field: AccountImportField): string {
  const names = FIELD_NAMES[field].join("|");
  const pattern = new RegExp(`(?:^|[^A-Za-z0-9_-])["']?(?:${names})["']?\\s*[:=]\\s*`, "im");
  const match = pattern.exec(source);
  if (!match) return "";
  const rest = source.slice(match.index + match[0].length).trim();
  const quoted = rest.match(/^"([^"\r\n]+)"|^'([^'\r\n]+)'/);
  if (quoted) return quoted[1] ?? quoted[2] ?? "";
  return rest.split(/[;,}\r\n]/, 1)[0]?.trim() ?? "";
}

export function extractAccountFields(text: string): AccountImportDraft {
  const source = String(text ?? "").trim();
  const draft: AccountImportDraft = {};
  if (!source) return draft;
  const fields = lookup();
  let parsed: unknown = null;
  try {
    parsed = JSON.parse(source);
  } catch {
    const start = source.search(/[{[]/);
    if (start >= 0) {
      try {
        parsed = JSON.parse(source.slice(start));
      } catch {
        parsed = null;
      }
    }
  }
  if (parsed) visit(parsed, draft, fields, 0);
  for (const field of FIELD_ORDER) {
    if (draft[field] === undefined) {
      const value = findPlainField(source, field);
      if (value) draft[field] = field === "phone" ? value.replace(/[\s-]/g, "") : value;
    }
  }
  return draft;
}

export function validateAccountImportDraft(draft: AccountImportDraft): string {
  for (const field of FIELD_ORDER) {
    const value = draft[field];
    if (value === undefined) continue;
    if (!value || /[\r\n]/.test(value) || value.length > LIMITS[field]) {
      return `${field} 格式不正确：不能为空、不能包含换行符且长度不得超过 ${LIMITS[field]}。`;
    }
  }
  if (draft.phone !== undefined && !/^\+?[0-9_-]{3,64}$/.test(draft.phone)) {
    return "phone 格式不正确：仅数字及 + - _，长度 3–64。";
  }
  return "";
}

export interface AccountImportParseResult {
  ok: boolean;
  draft: AccountImportDraft;
  matched: AccountImportField[];
  message: string;
}

const DISPLAY_NAMES: Record<AccountImportField, string> = {
  token: "token",
  phone: "phone",
  deviceId: "deviceId",
  label: "label",
  cookie: "Cookie",
};

export function parseAccountImport(text: string): AccountImportParseResult {
  const source = String(text ?? "").trim();
  if (!source) {
    return { ok: false, draft: {}, matched: [], message: "请先粘贴控制台输出的 JSON 或键值文本。" };
  }
  const draft = extractAccountFields(source);
  const matched = FIELD_ORDER.filter((field) => draft[field] !== undefined);
  if (matched.length === 0) {
    return { ok: false, draft, matched, message: "未识别到 token、phone、deviceId、label 或 Cookie，请检查粘贴内容。" };
  }
  const error = validateAccountImportDraft(draft);
  if (error) return { ok: false, draft, matched, message: error };
  return {
    ok: true,
    draft,
    matched,
    message: `已回填：${matched.map((field) => DISPLAY_NAMES[field]).join("、")}`,
  };
}

/** The console snippet users paste into the 移动看家 web page to dump the
 * session fields. Only reads the page's own storage; sends nothing. */
export function accountFetchScript(): string {
  return `// 在移动看家网页的浏览器 Console 中粘贴执行；只读取当前页面存储，不会发送数据。
(() => {
  const aliases = {
    token: ["token", "authorizationtoken", "authtoken"],
    phone: ["phone", "userid", "mobile", "phonenumber"],
    deviceId: ["deviceid"]
  };
  const lookup = {};
  Object.entries(aliases).forEach(([field, names]) => names.forEach((name) => { lookup[name] = field; }));
  const normalizeKey = (key) => String(key).toLowerCase().replace(/[^a-z0-9]/g, "");
  const clean = (value) => String(value ?? "").trim().replace(/^['"]|['"]$/g, "");
  const result = {};
  const assign = (field, rawValue) => {
    if (!field || result[field] || (typeof rawValue !== "string" && typeof rawValue !== "number")) return;
    const value = clean(rawValue);
    if (value) result[field] = value;
  };
  const visit = (value, depth) => {
    if (value === null || value === undefined || depth > 4) return;
    if (typeof value === "string") {
      const trimmed = value.trim();
      if (trimmed.startsWith("{") || trimmed.startsWith("[")) {
        try { visit(JSON.parse(trimmed), depth + 1); } catch (_) {}
      }
      return;
    }
    if (typeof value !== "object") return;
    Object.keys(value).forEach((key) => {
      const field = lookup[normalizeKey(key)];
      const nested = value[key];
      assign(field, nested);
      visit(nested, depth + 1);
    });
  };
  ["sessionStorage", "localStorage"].forEach((storageName) => {
    try {
      const storage = window[storageName];
      for (let index = 0; index < storage.length; index += 1) {
        const key = storage.key(index);
        assign(lookup[normalizeKey(key)], storage.getItem(key));
        visit(storage.getItem(key), 0);
      }
    } catch (_) {}
  });
  try { result.cookie = typeof document !== "undefined" ? clean(document.cookie) : ""; } catch (_) {}
  if (!result.cookie) delete result.cookie;
  const output = JSON.stringify(result);
  console.log(output);
  try { if (typeof copy === "function") copy(output); } catch (_) {}
})();`;
}
