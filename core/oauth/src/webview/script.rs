use std::collections::{HashMap, HashSet};

use serde::Serialize;

use crate::webview::models::{WebviewKeyRule, WebviewStorageType};

#[derive(Serialize)]
struct IndexedDbTarget<'a> {
    database: &'a str,
    store: &'a str,
    key: &'a str,
}

/// Builds a targeted JS snippet reading only exact allowlisted `localStorage`
/// and `IndexedDB` keys.
#[tracing::instrument(level = "debug", skip_all)]
pub fn build_storage_capture_script(
    origin: &str,
    rules: &[WebviewKeyRule],
    request_id: &str,
    post_expr: &str,
) -> Option<String> {
    let mut local_keys = Vec::new();
    let mut indexed_targets = Vec::new();

    for rule in rules {
        if rule.origin != origin {
            // Only extract keys scoped to the current page origin.
        } else {
            match rule.storage {
                WebviewStorageType::LocalStorage => local_keys.push(rule.key.as_str()),
                WebviewStorageType::IndexedDb => {
                    if let (Some(database), Some(store)) =
                        (rule.database.as_deref(), rule.store.as_deref())
                    {
                        indexed_targets.push(IndexedDbTarget {
                            database,
                            store,
                            key: rule.key.as_str(),
                        });
                    }
                }
                WebviewStorageType::Cookie => {}
            }
        }
    }

    if local_keys.is_empty() && indexed_targets.is_empty() {
        return None;
    }

    let origin_json = serde_json::to_string(origin).ok()?;
    let request_id_json = serde_json::to_string(request_id).ok()?;
    let local_keys_json = serde_json::to_string(&local_keys).ok()?;
    let indexed_targets_json = serde_json::to_string(&indexed_targets).ok()?;

    Some(format!(
        r#"(async () => {{
  const expectedOrigin = {origin_json};
  const requestId = {request_id_json};
  const entries = [];
  if (window.location.origin !== expectedOrigin) {{
    return;
  }}
  const localKeys = {local_keys_json};
  for (const key of localKeys) {{
    try {{
      const val = window.localStorage.getItem(key);
      if (val !== null && val !== undefined && val !== "") {{
        entries.push({{ storage: "local_storage", origin: expectedOrigin, key, database: null, store: null, value: String(val) }});
      }}
    }} catch (_e) {{}}
  }}
  const readIndexedDb = (target) => new Promise((resolve) => {{
    let created = false;
    try {{
      const req = window.indexedDB.open(target.database);
      req.onupgradeneeded = () => {{
        created = true;
        try {{ req.transaction.abort(); }} catch (_e) {{}}
      }};
      req.onerror = () => resolve(null);
      req.onblocked = () => resolve(null);
      req.onsuccess = () => {{
        const db = req.result;
        if (created || !db.objectStoreNames.contains(target.store)) {{
          db.close();
          resolve(null);
          return;
        }}
        try {{
          const tx = db.transaction(target.store, "readonly");
          const getReq = tx.objectStore(target.store).get(target.key);
          getReq.onerror = () => {{ db.close(); resolve(null); }};
          getReq.onsuccess = () => {{
            const raw = getReq.result;
            db.close();
            if (raw === undefined || raw === null) {{
              resolve(null);
              return;
            }}
            const val = typeof raw === "string" ? raw : JSON.stringify(raw);
            if (val && val !== "") {{
              resolve({{ storage: "indexed_db", origin: expectedOrigin, key: target.key, database: target.database, store: target.store, value: val }});
            }} else {{
              resolve(null);
            }}
          }};
        }} catch (_e) {{
          db.close();
          resolve(null);
        }}
      }};
    }} catch (_e) {{
      resolve(null);
    }}
  }});
  const indexedTargets = {indexed_targets_json};
  for (const target of indexedTargets) {{
    const entry = await readIndexedDb(target);
    if (entry !== null) {{
      entries.push(entry);
    }}
  }}
  const payload = JSON.stringify({{ request_id: requestId, origin: expectedOrigin, entries }});
  {post_expr};
}})();"#
    ))
}

/// Parses a semicolon-delimited Cookie header and keeps only exact-name matches
/// in `allowed_names`.
#[tracing::instrument(level = "debug", skip_all)]
pub fn parse_cookie_header(
    cookie_header: &str,
    allowed_names: &HashSet<&str>,
) -> HashMap<String, String> {
    let mut matched = HashMap::new();
    for part in cookie_header.split(';') {
        if let Some((raw_name, raw_value)) = part.split_once('=') {
            let name = raw_name.trim();
            let value = raw_value.trim();
            if allowed_names.contains(name) && !value.is_empty() {
                matched.insert(name.to_string(), value.to_string());
            }
        }
    }
    matched
}
