//! Built-in redirect placeholders and uBlock Origin-compatible scriptlets
//! for `adblock-rust`.
//!
//! Having these compiled into Oxyd keeps `$redirect=` rules (e.g.
//! `static.doubleclick.net/instream/ad_status.js$redirect=noopjs`) and
//! `##+js(...)` scriptlets (essential for YouTube's `ytInitialPlayerResponse`,
//! `/youtubei/v1/player` fetch/XHR payloads, and anti-adblock bypasses)
//! working immediately and offline, without waiting on an external resource
//! bundle.
use adblock::resources::{MimeType, PermissionMask, Resource, ResourceType};

/// Permission mask granted only to trusted official filter lists (matches
/// Brave's `list_catalog.json` convention where `permission_mask = 1`).
pub const TRUSTED_PERMISSION: PermissionMask = PermissionMask::from_bits(1);

const STANDARD_ALPHABET: &[u8; 64] =
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Minimal RFC 4648 base64 encoder so we avoid adding a crate dependency.
pub fn encode_base64(input: &[u8]) -> String {
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    let mut i = 0;
    while i + 3 <= input.len() {
        let n = ((input[i] as u32) << 16) | ((input[i + 1] as u32) << 8) | (input[i + 2] as u32);
        out.push(STANDARD_ALPHABET[((n >> 18) & 0x3f) as usize] as char);
        out.push(STANDARD_ALPHABET[((n >> 12) & 0x3f) as usize] as char);
        out.push(STANDARD_ALPHABET[((n >> 6) & 0x3f) as usize] as char);
        out.push(STANDARD_ALPHABET[(n & 0x3f) as usize] as char);
        i += 3;
    }
    match input.len() - i {
        1 => {
            let n = (input[i] as u32) << 16;
            out.push(STANDARD_ALPHABET[((n >> 18) & 0x3f) as usize] as char);
            out.push(STANDARD_ALPHABET[((n >> 12) & 0x3f) as usize] as char);
            out.push('=');
            out.push('=');
        }
        2 => {
            let n = ((input[i] as u32) << 16) | ((input[i + 1] as u32) << 8);
            out.push(STANDARD_ALPHABET[((n >> 18) & 0x3f) as usize] as char);
            out.push(STANDARD_ALPHABET[((n >> 12) & 0x3f) as usize] as char);
            out.push(STANDARD_ALPHABET[((n >> 6) & 0x3f) as usize] as char);
            out.push('=');
        }
        _ => {}
    }
    out
}

/// Minimal RFC 4648 base64 decoder for `adblock-rust` `data:` redirect URLs.
pub fn decode_base64(input: &str) -> Option<Vec<u8>> {
    fn val(b: u8) -> Option<u8> {
        match b {
            b'A'..=b'Z' => Some(b - b'A'),
            b'a'..=b'z' => Some(b - b'a' + 26),
            b'0'..=b'9' => Some(b - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }
    let bytes: Vec<u8> = input
        .bytes()
        .filter(|b| !b.is_ascii_whitespace())
        .collect();
    if bytes.is_empty() {
        return Some(Vec::new());
    }
    if !bytes.len().is_multiple_of(4) {
        return None;
    }
    let mut out = Vec::with_capacity((bytes.len() / 4) * 3);
    for chunk in bytes.as_chunks::<4>().0 {
        let a = val(chunk[0])?;
        let b = val(chunk[1])?;
        out.push((a << 2) | (b >> 4));
        if chunk[2] != b'=' {
            let c = val(chunk[2])?;
            out.push((b << 4) | (c >> 2));
            if chunk[3] != b'=' {
                let d = val(chunk[3])?;
                out.push((c << 6) | d);
            }
        } else if chunk[3] != b'=' {
            return None;
        }
    }
    Some(out)
}

fn mime_resource(name: &str, aliases: &[&str], mime: MimeType, bytes: &[u8]) -> Resource {
    Resource {
        name: name.to_owned(),
        aliases: aliases.iter().map(|s| (*s).to_owned()).collect(),
        kind: ResourceType::Mime(mime),
        content: encode_base64(bytes),
        dependencies: Vec::new(),
        permission: PermissionMask::default(),
    }
}

fn scriptlet(name: &str, aliases: &[&str], code: &str, trusted: bool) -> Resource {
    debug_assert!(
        code.starts_with("function "),
        "scriptlet {name} must start with `function `"
    );
    Resource {
        name: name.to_owned(),
        aliases: aliases.iter().map(|s| (*s).to_owned()).collect(),
        kind: ResourceType::Mime(MimeType::ApplicationJavascript),
        content: encode_base64(code.as_bytes()),
        dependencies: Vec::new(),
        permission: if trusted {
            TRUSTED_PERMISSION
        } else {
            PermissionMask::default()
        },
    }
}

// 1x1 transparent GIF (43 bytes)
const TRANSPARENT_GIF: &[u8] = &[
    0x47, 0x49, 0x46, 0x38, 0x39, 0x61, 0x01, 0x00, 0x01, 0x00, 0x80, 0x00, 0x00, 0x00, 0x00,
    0x00, 0xff, 0xff, 0xff, 0x21, 0xf9, 0x04, 0x01, 0x00, 0x00, 0x00, 0x00, 0x2c, 0x00, 0x00,
    0x00, 0x00, 0x01, 0x00, 0x01, 0x00, 0x00, 0x02, 0x02, 0x44, 0x01, 0x00, 0x3b,
];

// 1x1 transparent PNG (67 bytes)
const TRANSPARENT_PNG: &[u8] = &[
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44,
    0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f,
    0x15, 0xc4, 0x89, 0x00, 0x00, 0x00, 0x0a, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0x60,
    0x00, 0x00, 0x00, 0x02, 0x00, 0x01, 0x54, 0xa2, 0x4f, 0x5f, 0x00, 0x00, 0x00, 0x00, 0x49,
    0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
];

// All function-style scriptlets MUST start with `function <name>(` (no leading
// whitespace) so adblock-rust extracts the function name, emits each definition
// once, and safely JSON-encodes all arguments at call sites.

const SET_CONSTANT_JS: &str = r#"function oxydSetConstant(chain, rawVal) {
  if (!chain || typeof chain !== 'string') return;
  const parseValue = (v) => {
    switch (v) {
      case 'undefined': return undefined;
      case 'false': return false;
      case 'true': return true;
      case 'null': return null;
      case 'emptyStr': case "''": case '""': return '';
      case 'emptyObj': return {};
      case 'emptyArr': return [];
      case 'noopFunc': return function(){};
      case 'trueFunc': return function(){ return true; };
      case 'falseFunc': return function(){ return false; };
      default: {
        if (/^-?\d+(\.\d+)?$/.test(v)) return Number(v);
        return v;
      }
    }
  };
  const constantVal = parseValue(rawVal);
  const parts = chain.split('.');
  const regKey = '__oxydSetConstReg';
  let reg = window[regKey];
  if (!reg) {
    reg = { traps: new Map(), hooked: new WeakSet() };
    try {
      Object.defineProperty(window, regKey, { value: reg, enumerable: false, configurable: false });
    } catch (_) { window[regKey] = reg; }
  }
  const sanitizeObj = (obj, pathParts) => {
    if (!obj || typeof obj !== 'object') return;
    if (pathParts.length === 1) {
      const leaf = pathParts[0];
      try {
        Object.defineProperty(obj, leaf, {
          configurable: true,
          enumerable: constantVal !== undefined,
          get() { return constantVal; },
          set() {}
        });
      } catch (_) {
        try { obj[leaf] = constantVal; } catch (_) {}
      }
      return;
    }
    const head = pathParts[0];
    const rest = pathParts.slice(1);
    if (head in obj && obj[head] && typeof obj[head] === 'object') {
      sanitizeObj(obj[head], rest);
    }
    const desc = Object.getOwnPropertyDescriptor(obj, head);
    if (desc && !desc.configurable) return;
    let current = obj[head];
    const prevGet = desc && desc.get;
    const prevSet = desc && desc.set;
    try {
      Object.defineProperty(obj, head, {
        configurable: true,
        enumerable: desc ? desc.enumerable : true,
        get() {
          const val = prevGet ? prevGet.call(this) : current;
          if (val && typeof val === 'object') sanitizeObj(val, rest);
          return val;
        },
        set(val) {
          if (val && typeof val === 'object') sanitizeObj(val, rest);
          current = val;
          if (prevSet) prevSet.call(this, val);
        }
      });
    } catch (_) {}
  };
  if (parts.length === 1) {
    sanitizeObj(window, parts);
    return;
  }
  const root = parts[0];
  const rest = parts.slice(1);
  if (!reg.traps.has(root)) {
    reg.traps.set(root, []);
    const existing = Object.getOwnPropertyDescriptor(window, root);
    if (!existing || existing.configurable) {
      let cur = window[root];
      const prevGet = existing && existing.get;
      const prevSet = existing && existing.set;
      const applyAll = (val) => {
        if (!val || typeof val !== 'object') return;
        for (const p of reg.traps.get(root)) sanitizeObj(val, p);
      };
      try {
        Object.defineProperty(window, root, {
          configurable: true,
          enumerable: existing ? existing.enumerable : true,
          get() {
            const val = prevGet ? prevGet.call(this) : cur;
            applyAll(val);
            return val;
          },
          set(val) {
            applyAll(val);
            cur = val;
            if (prevSet) prevSet.call(this, val);
          }
        });
      } catch (_) {}
    }
  }
  reg.traps.get(root).push(rest);
  try {
    if (window[root] && typeof window[root] === 'object') sanitizeObj(window[root], rest);
  } catch (_) {}
}"#;

const JSON_PRUNE_JS: &str = r#"function oxydJsonPrune(rawPrunePaths, rawNeedlePaths) {
  if (!rawPrunePaths) return;
  const prunePaths = rawPrunePaths.split(/ +/).filter(Boolean);
  const needlePaths = rawNeedlePaths ? rawNeedlePaths.split(/ +/).filter(Boolean) : [];
  const hasPath = (obj, parts) => {
    let cur = obj;
    for (let i = 0; i < parts.length; i++) {
      if (cur == null || typeof cur !== 'object') return false;
      const p = parts[i];
      if (p === '[]' || p === '[-]') {
        if (!Array.isArray(cur)) return false;
        const rest = parts.slice(i + 1);
        return cur.some((item) => hasPath(item, rest));
      }
      if (!(p in cur)) return false;
      cur = cur[p];
    }
    return true;
  };
  const delPath = (obj, parts, idx) => {
    if (obj == null || typeof obj !== 'object') return;
    const p = parts[idx];
    if (p === '[]' || p === '[-]') {
      if (!Array.isArray(obj)) return;
      if (idx === parts.length - 1) return;
      if (p === '[-]') {
        for (let i = obj.length - 1; i >= 0; i--) {
          if (hasPath(obj[i], parts.slice(idx + 1))) {
            obj.splice(i, 1);
          } else {
            delPath(obj[i], parts, idx + 1);
          }
        }
      } else {
        for (let i = 0; i < obj.length; i++) delPath(obj[i], parts, idx + 1);
      }
      return;
    }
    if (idx === parts.length - 1) {
      if (p in obj) delete obj[p];
      return;
    }
    if (p in obj) delPath(obj[p], parts, idx + 1);
  };
  const prune = (root) => {
    if (root == null || typeof root !== 'object') return root;
    if (needlePaths.length > 0 && !needlePaths.every((np) => hasPath(root, np.split('.')))) {
      return root;
    }
    for (const pp of prunePaths) {
      delPath(root, pp.split('.'), 0);
    }
    return root;
  };
  const origParse = JSON.parse;
  JSON.parse = new Proxy(origParse, {
    apply(target, thisArg, args) {
      const res = Reflect.apply(target, thisArg, args);
      return prune(res);
    }
  });
  if (window.Response && Response.prototype && Response.prototype.json) {
    const origJson = Response.prototype.json;
    Response.prototype.json = new Proxy(origJson, {
      apply(target, thisArg, args) {
        return Reflect.apply(target, thisArg, args).then((data) => prune(data));
      }
    });
  }
}"#;

const JSON_PRUNE_FETCH_JS: &str = r#"function oxydJsonPruneFetch(rawPrunePaths, rawNeedlePaths, ...extra) {
  if (!rawPrunePaths || typeof window.fetch !== 'function') return;
  const prunePaths = rawPrunePaths.split(/ +/).filter(Boolean);
  const needlePaths = rawNeedlePaths ? rawNeedlePaths.split(/ +/).filter(Boolean) : [];
  let urlPattern = '';
  for (let i = 0; i < extra.length; i++) {
    if (extra[i] === 'propsToMatch' && i + 1 < extra.length) {
      urlPattern = extra[i + 1];
      break;
    }
  }
  const makeMatcher = (pat) => {
    if (!pat) return () => true;
    const m = /^\/(.+)\/([a-z]*)$/.exec(pat);
    if (m) {
      try {
        const re = new RegExp(m[1], m[2]);
        return (u) => re.test(u);
      } catch (_) {}
    }
    const clean = pat.replace(/^url:/, '');
    return (u) => u.includes(clean);
  };
  const matchesUrl = makeMatcher(urlPattern);
  const hasPath = (obj, parts) => {
    let cur = obj;
    for (let i = 0; i < parts.length; i++) {
      if (cur == null || typeof cur !== 'object') return false;
      const p = parts[i];
      if (p === '[]' || p === '[-]') {
        if (!Array.isArray(cur)) return false;
        const rest = parts.slice(i + 1);
        return cur.some((item) => hasPath(item, rest));
      }
      if (!(p in cur)) return false;
      cur = cur[p];
    }
    return true;
  };
  const delPath = (obj, parts, idx) => {
    if (obj == null || typeof obj !== 'object') return;
    const p = parts[idx];
    if (p === '[]' || p === '[-]') {
      if (!Array.isArray(obj)) return;
      if (idx === parts.length - 1) return;
      if (p === '[-]') {
        for (let i = obj.length - 1; i >= 0; i--) {
          if (hasPath(obj[i], parts.slice(idx + 1))) obj.splice(i, 1);
          else delPath(obj[i], parts, idx + 1);
        }
      } else {
        for (let i = 0; i < obj.length; i++) delPath(obj[i], parts, idx + 1);
      }
      return;
    }
    if (idx === parts.length - 1) {
      if (p in obj) delete obj[p];
      return;
    }
    if (p in obj) delPath(obj[p], parts, idx + 1);
  };
  const prune = (root) => {
    if (root == null || typeof root !== 'object') return root;
    if (needlePaths.length > 0 && !needlePaths.every((np) => hasPath(root, np.split('.')))) {
      return root;
    }
    for (const pp of prunePaths) delPath(root, pp.split('.'), 0);
    return root;
  };
  const origFetch = window.fetch;
  window.fetch = new Proxy(origFetch, {
    apply(target, thisArg, args) {
      let url = '';
      try {
        const req = args[0];
        url = typeof req === 'string' ? req : (req && req.url ? req.url : String(req || ''));
      } catch (_) {}
      const promise = Reflect.apply(target, thisArg, args);
      if (!matchesUrl(url)) return promise;
      return promise.then((response) => {
        if (!response || response.status === 204 || response.status === 205 || response.status === 304) return response;
        const ct = (response.headers && response.headers.get('content-type')) || '';
        if (ct && !/(json|text|javascript)/i.test(ct)) return response;
        const clone = response.clone();
        return clone.text().then((text) => {
          let data;
          try { data = JSON.parse(text); } catch (_) { return response; }
          prune(data);
          const headers = new Headers(response.headers);
          headers.delete('content-length');
          const out = new Response(JSON.stringify(data), {
            status: response.status,
            statusText: response.statusText,
            headers
          });
          for (const [k, v] of [['url', response.url], ['type', response.type], ['redirected', response.redirected]]) {
            try { Object.defineProperty(out, k, { value: v }); } catch (_) {}
          }
          return out;
        }).catch(() => response);
      });
    }
  });
}"#;

const JSON_PRUNE_XHR_JS: &str = r#"function oxydJsonPruneXhr(rawPrunePaths, rawNeedlePaths, ...extra) {
  if (!rawPrunePaths || typeof XMLHttpRequest === 'undefined') return;
  const prunePaths = rawPrunePaths.split(/ +/).filter(Boolean);
  const needlePaths = rawNeedlePaths ? rawNeedlePaths.split(/ +/).filter(Boolean) : [];
  let urlPattern = '';
  for (let i = 0; i < extra.length; i++) {
    if (extra[i] === 'propsToMatch' && i + 1 < extra.length) {
      urlPattern = extra[i + 1];
      break;
    }
  }
  const makeMatcher = (pat) => {
    if (!pat) return () => true;
    const m = /^\/(.+)\/([a-z]*)$/.exec(pat);
    if (m) {
      try {
        const re = new RegExp(m[1], m[2]);
        return (u) => re.test(u);
      } catch (_) {}
    }
    const clean = pat.replace(/^url:/, '');
    return (u) => u.includes(clean);
  };
  const matchesUrl = makeMatcher(urlPattern);
  const delPath = (obj, parts, idx) => {
    if (obj == null || typeof obj !== 'object') return;
    const p = parts[idx];
    if (p === '[]' || p === '[-]') {
      if (!Array.isArray(obj)) return;
      for (let i = 0; i < obj.length; i++) delPath(obj[i], parts, idx + 1);
      return;
    }
    if (idx === parts.length - 1) {
      if (p in obj) delete obj[p];
      return;
    }
    if (p in obj) delPath(obj[p], parts, idx + 1);
  };
  const urls = new WeakMap();
  const origOpen = XMLHttpRequest.prototype.open;
  XMLHttpRequest.prototype.open = function(method, url) {
    try { urls.set(this, String(url || '')); } catch (_) {}
    return origOpen.apply(this, arguments);
  };
  const transform = (raw) => {
    if (typeof raw !== 'string') return raw;
    try {
      const data = JSON.parse(raw);
      if (needlePaths.length > 0 && !needlePaths.every((np) => np in data)) return raw;
      for (const pp of prunePaths) delPath(data, pp.split('.'), 0);
      return JSON.stringify(data);
    } catch (_) { return raw; }
  };
  const textDesc = Object.getOwnPropertyDescriptor(XMLHttpRequest.prototype, 'responseText');
  if (textDesc && textDesc.get) {
    Object.defineProperty(XMLHttpRequest.prototype, 'responseText', {
      configurable: true,
      get() {
        const val = textDesc.get.call(this);
        const u = urls.get(this) || this.responseURL || '';
        return matchesUrl(u) ? transform(val) : val;
      }
    });
  }
  const respDesc = Object.getOwnPropertyDescriptor(XMLHttpRequest.prototype, 'response');
  if (respDesc && respDesc.get) {
    Object.defineProperty(XMLHttpRequest.prototype, 'response', {
      configurable: true,
      get() {
        const val = respDesc.get.call(this);
        const u = urls.get(this) || this.responseURL || '';
        if (!matchesUrl(u)) return val;
        if (typeof val === 'string') return transform(val);
        if (val && typeof val === 'object' && this.responseType === 'json') {
          try {
            const copy = JSON.parse(JSON.stringify(val));
            for (const pp of prunePaths) delPath(copy, pp.split('.'), 0);
            return copy;
          } catch (_) {}
        }
        return val;
      }
    });
  }
}"#;

const TRUSTED_RPFR_JS: &str = r#"function oxydTrustedRpfr(pattern, replacement, propsToMatch) {
  if (!pattern || typeof window.fetch !== 'function') return;
  const toRe = (p) => {
    const m = /^\/(.+)\/([a-z]*)$/.exec(p);
    if (m) {
      try {
        const flags = m[2].includes('g') ? m[2] : m[2] + 'g';
        return new RegExp(m[1], flags);
      } catch (_) {}
    }
    return null;
  };
  const patRe = toRe(pattern);
  const urlRe = propsToMatch ? (() => {
    const m = /^\/(.+)\/([a-z]*)$/.exec(propsToMatch);
    if (m) {
      try { return new RegExp(m[1], m[2]); } catch (_) {}
    }
    return null;
  })() : null;
  const urlMatches = (u) => {
    if (!propsToMatch) return true;
    if (urlRe) return urlRe.test(u);
    return u.includes(propsToMatch);
  };
  const repl = replacement == null ? '' : String(replacement);
  const origFetch = window.fetch;
  window.fetch = new Proxy(origFetch, {
    apply(target, thisArg, args) {
      let url = '';
      try {
        const req = args[0];
        url = typeof req === 'string' ? req : (req && req.url ? req.url : String(req || ''));
      } catch (_) {}
      const promise = Reflect.apply(target, thisArg, args);
      if (!urlMatches(url)) return promise;
      return promise.then((response) => {
        if (!response || response.status === 204 || response.status === 205 || response.status === 304) return response;
        const ct = (response.headers && response.headers.get('content-type')) || '';
        if (ct && !/(json|text|javascript)/i.test(ct)) return response;
        const clone = response.clone();
        return clone.text().then((text) => {
          const next = patRe ? text.replace(patRe, repl) : text.split(pattern).join(repl);
          if (next === text) return response;
          const headers = new Headers(response.headers);
          headers.delete('content-length');
          const out = new Response(next, {
            status: response.status,
            statusText: response.statusText,
            headers
          });
          for (const [k, v] of [['url', response.url], ['type', response.type], ['redirected', response.redirected]]) {
            try { Object.defineProperty(out, k, { value: v }); } catch (_) {}
          }
          return out;
        }).catch(() => response);
      });
    }
  });
}"#;

const TRUSTED_RXR_JS: &str = r#"function oxydTrustedRxr(pattern, replacement, urlFilter) {
  if (!pattern || typeof XMLHttpRequest === 'undefined') return;
  const patM = /^\/(.+)\/([a-z]*)$/.exec(pattern);
  let patRe = null;
  if (patM) {
    try {
      const flags = patM[2].includes('g') ? patM[2] : patM[2] + 'g';
      patRe = new RegExp(patM[1], flags);
    } catch (_) {}
  }
  const urlM = urlFilter ? /^\/(.+)\/([a-z]*)$/.exec(urlFilter) : null;
  let urlRe = null;
  if (urlM) {
    try { urlRe = new RegExp(urlM[1], urlM[2]); } catch (_) {}
  }
  const urlMatches = (u) => {
    if (!urlFilter) return true;
    if (urlRe) return urlRe.test(u);
    return u.includes(urlFilter);
  };
  const repl = replacement == null ? '' : String(replacement);
  const urls = new WeakMap();
  const origOpen = XMLHttpRequest.prototype.open;
  XMLHttpRequest.prototype.open = function(method, url) {
    try { urls.set(this, String(url || '')); } catch (_) {}
    return origOpen.apply(this, arguments);
  };
  const rewrite = (val) => {
    if (typeof val !== 'string') return val;
    return patRe ? val.replace(patRe, repl) : val.split(pattern).join(repl);
  };
  const textDesc = Object.getOwnPropertyDescriptor(XMLHttpRequest.prototype, 'responseText');
  if (textDesc && textDesc.get) {
    Object.defineProperty(XMLHttpRequest.prototype, 'responseText', {
      configurable: true,
      get() {
        const val = textDesc.get.call(this);
        const u = urls.get(this) || this.responseURL || '';
        return urlMatches(u) ? rewrite(val) : val;
      }
    });
  }
  const respDesc = Object.getOwnPropertyDescriptor(XMLHttpRequest.prototype, 'response');
  if (respDesc && respDesc.get) {
    Object.defineProperty(XMLHttpRequest.prototype, 'response', {
      configurable: true,
      get() {
        const val = respDesc.get.call(this);
        const u = urls.get(this) || this.responseURL || '';
        if (!urlMatches(u)) return val;
        if (typeof val === 'string') return rewrite(val);
        return val;
      }
    });
  }
}"#;

const PREVENT_DOM_BYPASS_JS: &str = r#"function oxydPreventDomBypass(methodChain, propName) {
  if (!methodChain || !propName) return;
  const parts = methodChain.split('.');
  let host = window;
  for (let i = 0; i < parts.length - 1; i++) {
    host = host && host[parts[i]];
    if (!host) return;
  }
  const method = parts[parts.length - 1];
  const orig = host[method];
  if (typeof orig !== 'function') return;
  host[method] = new Proxy(orig, {
    apply(target, thisArg, args) {
      const res = Reflect.apply(target, thisArg, args);
      try {
        const el = args[0];
        if (el && el.tagName === 'IFRAME' && el.contentWindow && propName in window) {
          el.contentWindow[propName] = window[propName];
        }
      } catch (_) {}
      return res;
    }
  });
}"#;

const NANO_STB_JS: &str = r#"function oxydNanoStb(needle, delay, boost) {
  const re = needle ? (() => {
    const m = /^\/(.+)\/([a-z]*)$/.exec(needle);
    if (m) { try { return new RegExp(m[1], m[2]); } catch (_) {} }
    return null;
  })() : null;
  const targetDelay = delay ? Number(delay) : 1000;
  const factor = boost ? Number(boost) : 0.05;
  if (!(factor > 0 && factor <= 1)) return;
  const orig = window.setTimeout;
  window.setTimeout = new Proxy(orig, {
    apply(target, thisArg, args) {
      const fn = args[0];
      const ms = Number(args[1] || 0);
      if (ms === targetDelay || (targetDelay && Math.abs(ms - targetDelay) < 50)) {
        const src = typeof fn === 'function' ? fn.toString() : String(fn || '');
        if (!needle || (re ? re.test(src) : src.includes(needle))) {
          args[1] = ms * factor;
        }
      }
      return Reflect.apply(target, thisArg, args);
    }
  });
}"#;

const AOPR_JS: &str = r#"function oxydAopr(chain) {
  if (!chain) return;
  const parts = chain.split('.');
  const throwErr = () => { throw new ReferenceError('oxyd-blocked'); };
  let owner = window;
  for (let i = 0; i < parts.length - 1; i++) {
    if (!owner || typeof owner !== 'object') return;
    owner = owner[parts[i]];
  }
  const prop = parts[parts.length - 1];
  try {
    Object.defineProperty(owner, prop, { get: throwErr, set() {}, configurable: true });
  } catch (_) {}
}"#;

const NO_FETCH_IF_JS: &str = r#"function oxydNoFetchIf(pattern) {
  if (!pattern || typeof window.fetch !== 'function') return;
  const m = /^\/(.+)\/([a-z]*)$/.exec(pattern);
  const re = m ? (() => { try { return new RegExp(m[1], m[2]); } catch (_) { return null; } })() : null;
  const matches = (u) => re ? re.test(u) : u.includes(pattern);
  const orig = window.fetch;
  window.fetch = new Proxy(orig, {
    apply(target, thisArg, args) {
      let url = '';
      try {
        const req = args[0];
        url = typeof req === 'string' ? req : (req && req.url ? req.url : String(req || ''));
      } catch (_) {}
      if (matches(url)) {
        return Promise.resolve(new Response('', { status: 200, headers: { 'content-type': 'text/plain' } }));
      }
      return Reflect.apply(target, thisArg, args);
    }
  });
}"#;

const NO_XHR_IF_JS: &str = r#"function oxydNoXhrIf(pattern) {
  if (!pattern || typeof XMLHttpRequest === 'undefined') return;
  const m = /^\/(.+)\/([a-z]*)$/.exec(pattern);
  const re = m ? (() => { try { return new RegExp(m[1], m[2]); } catch (_) { return null; } })() : null;
  const matches = (u) => re ? re.test(u) : u.includes(pattern);
  const blocked = new WeakSet();
  const origOpen = XMLHttpRequest.prototype.open;
  XMLHttpRequest.prototype.open = function(method, url) {
    if (matches(String(url || ''))) blocked.add(this);
    return origOpen.apply(this, arguments);
  };
  const origSend = XMLHttpRequest.prototype.send;
  XMLHttpRequest.prototype.send = function() {
    if (blocked.has(this)) {
      Object.defineProperty(this, 'readyState', { value: 4, configurable: true });
      Object.defineProperty(this, 'status', { value: 200, configurable: true });
      Object.defineProperty(this, 'responseText', { value: '', configurable: true });
      Object.defineProperty(this, 'response', { value: '', configurable: true });
      this.dispatchEvent(new Event('load'));
      this.dispatchEvent(new Event('loadend'));
      return;
    }
    return origSend.apply(this, arguments);
  };
}"#;

const AELD_JS: &str = r#"function oxydAeld(typeMatch, bodyMatch) {
  const mk = (p) => {
    if (!p) return () => true;
    const m = /^\/(.+)\/([a-z]*)$/.exec(p);
    if (m) { try { const r = new RegExp(m[1], m[2]); return (s) => r.test(s); } catch (_) {} }
    return (s) => s.includes(p);
  };
  const matchType = mk(typeMatch);
  const matchBody = mk(bodyMatch);
  const orig = EventTarget.prototype.addEventListener;
  EventTarget.prototype.addEventListener = new Proxy(orig, {
    apply(target, thisArg, args) {
      const type = String(args[0] || '');
      const fn = args[1];
      const body = fn ? String(fn) : '';
      if (matchType(type) && matchBody(body)) return;
      return Reflect.apply(target, thisArg, args);
    }
  });
}"#;

const NOWOIF_JS: &str = r#"function oxydNowoif(pattern) {
  const m = pattern ? /^\/(.+)\/([a-z]*)$/.exec(pattern) : null;
  const re = m ? (() => { try { return new RegExp(m[1], m[2]); } catch (_) { return null; } })() : null;
  const orig = window.open;
  window.open = new Proxy(orig, {
    apply(target, thisArg, args) {
      const url = String(args[0] || '');
      if (!pattern || (re ? re.test(url) : url.includes(pattern))) return null;
      return Reflect.apply(target, thisArg, args);
    }
  });
}"#;

/// Returns all built-in redirect placeholders and scriptlets for `Engine::use_resources`.
pub fn builtin_resources() -> Vec<Resource> {
    vec![
        // Redirect placeholders
        mime_resource(
            "noop.js",
            &[
                "noopjs",
                "googletagservices.com/gpt.js",
                "google-analytics.com/analytics.js",
                "google-analytics.com/ga.js",
                "googlesyndication.com/adsbygoogle.js",
                "amazon-adsystem.com/aax2/amzn_ads.js",
                "scorecardresearch.com/beacon.js",
                "outbrain.com/outbrain.js",
                "taboola.com/libtrc/impl.js",
                "doubleclick.net/instream/ad_status.js",
            ],
            MimeType::ApplicationJavascript,
            b"(()=>{})();",
        ),
        mime_resource(
            "noop.txt",
            &["nooptext", "empty"],
            MimeType::TextPlain,
            b"",
        ),
        mime_resource("noop.css", &["noopcss"], MimeType::TextCss, b""),
        mime_resource(
            "noop.html",
            &["noopframe", "subdocument"],
            MimeType::TextHtml,
            b"<!doctype html>",
        ),
        mime_resource("noop.json", &["noopjson"], MimeType::ApplicationJson, b"{}"),
        mime_resource(
            "1x1.gif",
            &["1x1-transparent.gif"],
            MimeType::ImageGif,
            TRANSPARENT_GIF,
        ),
        mime_resource(
            "2x2.png",
            &["2x2-transparent.png"],
            MimeType::ImagePng,
            TRANSPARENT_PNG,
        ),
        // Standard (untrusted) scriptlets
        scriptlet("set-constant.js", &["set.js"], SET_CONSTANT_JS, false),
        scriptlet("json-prune.js", &[], JSON_PRUNE_JS, false),
        scriptlet(
            "json-prune-fetch-response.js",
            &[],
            JSON_PRUNE_FETCH_JS,
            false,
        ),
        scriptlet(
            "json-prune-xhr-response.js",
            &[],
            JSON_PRUNE_XHR_JS,
            false,
        ),
        scriptlet(
            "nano-setTimeout-booster.js",
            &["nano-stb.js"],
            NANO_STB_JS,
            false,
        ),
        scriptlet("abort-on-property-read.js", &["aopr.js"], AOPR_JS, false),
        scriptlet("no-fetch-if.js", &[], NO_FETCH_IF_JS, false),
        scriptlet("no-xhr-if.js", &[], NO_XHR_IF_JS, false),
        scriptlet(
            "addEventListener-defuser.js",
            &["aeld.js"],
            AELD_JS,
            false,
        ),
        scriptlet("no-window-open-if.js", &["nowoif.js"], NOWOIF_JS, false),
        // Trusted scriptlets (only authorized for trusted official lists)
        scriptlet(
            "trusted-replace-fetch-response.js",
            &["trusted-rpfr.js"],
            TRUSTED_RPFR_JS,
            true,
        ),
        scriptlet(
            "trusted-replace-xhr-response.js",
            &["trusted-rxr.js"],
            TRUSTED_RXR_JS,
            true,
        ),
        scriptlet(
            "trusted-prevent-dom-bypass.js",
            &[],
            PREVENT_DOM_BYPASS_JS,
            true,
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use adblock::resources::InMemoryResourceStorage;

    #[test]
    fn all_builtin_resources_register_without_conflicts_or_errors() {
        let resources = builtin_resources();
        let mut storage = InMemoryResourceStorage::default();
        for res in resources {
            let name = res.name.clone();
            storage
                .add_resource(res)
                .unwrap_or_else(|e| panic!("failed to add resource {name}: {e}"));
        }
    }

    #[test]
    fn base64_round_trip() {
        for sample in [b"".as_slice(), b"a", b"ab", b"abc", b"hello youtube ads"] {
            let encoded = encode_base64(sample);
            let decoded = decode_base64(&encoded).unwrap();
            assert_eq!(decoded, sample);
        }
    }
}
