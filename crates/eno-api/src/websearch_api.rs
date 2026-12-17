use eno_ext::http_wire::send_http_request;
use eno_ext::{host::runtime_host, spawn_promise};
use eno_js::{ErrorKind, JsValue, JsVm};
use std::cell::RefCell;
use std::collections::{HashSet, VecDeque};
use std::path::Path;
use std::rc::Rc;
use std::time::Instant;
use tantivy::collector::TopDocs;
use tantivy::query::QueryParser;
use tantivy::schema::{Field, Schema, STORED, STRING, TEXT, TantivyDocument, Term, Value as _};
use tantivy::snippet::SnippetGenerator;
use tantivy::{Index, IndexReader, IndexWriter, ReloadPolicy};

fn spawn_api_promise<F, Fut>(
    vm: &JsVm,
    host: &Rc<dyn eno_ext::RuntimeHost>,
    fut: Fut,
) -> Result<JsValue, JsValue>
where
    Fut: std::future::Future<Output = Result<F, String>> + 'static,
    F: FnOnce(&JsVm) -> Result<JsValue, JsValue> + 'static,
{
    spawn_promise(vm, host, async move {
        fut.await
            .map(|f| Box::new(f) as Box<dyn FnOnce(&JsVm) -> Result<JsValue, JsValue>>)
            .map_err(|msg| (None, msg))
    })
}

struct SearchFields {
    url: Field,
    domain: Field,
    title: Field,
    description: Field,
    body: Field,
    fetched_at: Field,
}

struct SearchIndexState {
    index: Index,
    writer: Option<IndexWriter>,
    reader: IndexReader,
    fields: SearchFields,
}

impl SearchIndexState {
    fn open(dir_opt: Option<&Path>) -> Result<Self, String> {
        let mut sb = Schema::builder();
        let _ = sb.add_text_field("url", STRING | STORED);
        let _ = sb.add_text_field("domain", STRING | STORED);
        let _ = sb.add_text_field("title", TEXT | STORED);
        let _ = sb.add_text_field("description", TEXT | STORED);
        let _ = sb.add_text_field("body", TEXT | STORED);
        let _ = sb.add_text_field("fetchedAt", STRING | STORED);
        let schema = sb.build();

        let index = match dir_opt {
            Some(dir) => {
                std::fs::create_dir_all(dir)
                    .map_err(|e| format!("Failed creating index dir '{}': {e}", dir.display()))?;
                Index::open_or_create(
                    tantivy::directory::MmapDirectory::open(dir)
                        .map_err(|e| format!("Failed opening index dir: {e}"))?,
                    schema,
                )
                .map_err(|e| format!("Failed opening/creating Tantivy index: {e}"))?
            }
            None => Index::create_in_ram(schema),
        };

        // Resolve fields from potentially pre-existing on-disk schema safely
        let actual_schema = index.schema();
        let fields = SearchFields {
            url: actual_schema.get_field("url").map_err(|e| e.to_string())?,
            domain: actual_schema.get_field("domain").map_err(|e| e.to_string())?,
            title: actual_schema.get_field("title").map_err(|e| e.to_string())?,
            description: actual_schema.get_field("description").map_err(|e| e.to_string())?,
            body: actual_schema.get_field("body").map_err(|e| e.to_string())?,
            fetched_at: actual_schema.get_field("fetchedAt").map_err(|e| e.to_string())?,
        };

        let reader = index
            .reader_builder()
            .reload_policy(ReloadPolicy::Manual)
            .try_into()
            .map_err(|e| format!("Failed creating Tantivy IndexReader: {e}"))?;

        Ok(Self {
            index,
            writer: None,
            reader,
            fields,
        })
    }

    fn ensure_writer(&mut self) -> Result<&mut IndexWriter, String> {
        if self.writer.is_none() {
            // Single-threaded 15MB writer fits comfortably on memory-constrained hosts
            let w = self
                .index
                .writer_with_num_threads(1, 15_000_000)
                .map_err(|e| format!("Failed creating Tantivy IndexWriter: {e}"))?;
            self.writer = Some(w);
        }
        Ok(self.writer.as_mut().unwrap())
    }

    fn delete_url(&mut self, url: &str) -> Result<(), String> {
        let term = Term::from_field_text(self.fields.url, url);
        self.ensure_writer()?.delete_term(term);
        Ok(())
    }

    fn upsert_doc(&mut self, page: &IndexedDocInput) -> Result<(), String> {
        let domain = url::Url::parse(&page.url)
            .ok()
            .and_then(|u| u.host_str().map(ToString::to_string))
            .unwrap_or_default();
        let url_term = Term::from_field_text(self.fields.url, &page.url);
        let mut d = TantivyDocument::default();
        d.add_text(self.fields.url, &page.url);
        d.add_text(self.fields.domain, &domain);
        d.add_text(self.fields.title, &page.title);
        d.add_text(self.fields.description, &page.description);
        d.add_text(self.fields.body, &page.body);
        d.add_text(self.fields.fetched_at, &page.fetched_at);
        let writer = self.ensure_writer()?;
        writer.delete_term(url_term);
        writer
            .add_document(d)
            .map_err(|e| format!("Tantivy add_document failed: {e}"))?;
        Ok(())
    }

    fn commit(&mut self) -> Result<(), String> {
        if let Some(mut writer) = self.writer.take() {
            writer
                .commit()
                .map_err(|e| format!("Tantivy commit failed: {e}"))?;
        }
        self.reader
            .reload()
            .map_err(|e| format!("Tantivy reader reload failed: {e}"))?;
        Ok(())
    }

    fn close(&mut self) {
        self.writer.take();
    }

    fn search(
        &self,
        raw_query: &str,
        limit: usize,
        include_body: bool,
    ) -> Result<SearchResponse, String> {
        let start = Instant::now();
        let searcher = self.reader.searcher();
        let mut qp = QueryParser::for_index(
            &self.index,
            vec![self.fields.title, self.fields.description, self.fields.body],
        );
        qp.set_field_boost(self.fields.title, 3.0);
        qp.set_field_boost(self.fields.description, 1.5);

        let query = match qp.parse_query(raw_query) {
            Ok(q) => q,
            Err(_) => {
                // Sanitize punctuation for human queries if Tantivy syntax fails
                let safe: String = raw_query
                    .chars()
                    .map(|c| if c.is_alphanumeric() || c.is_whitespace() { c } else { ' ' })
                    .collect();
                qp.parse_query(safe.trim())
                    .map_err(|e| format!("Invalid search query: {e}"))?
            }
        };

        let top_docs = searcher
            .search(&query, &TopDocs::with_limit(limit.max(1)).order_by_score())
            .map_err(|e| format!("Tantivy search failed: {e}"))?;

        let snippet_gen = SnippetGenerator::create(&searcher, &*query, self.fields.body).ok();
        let mut hits = Vec::with_capacity(top_docs.len());

        for (score, addr) in top_docs {
            let doc: TantivyDocument = searcher
                .doc(addr)
                .map_err(|e| format!("Tantivy doc fetch failed: {e}"))?;
            let get_s = |f: Field| {
                doc.get_first(f)
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string()
            };
            let title = get_s(self.fields.title);
            let url = get_s(self.fields.url);
            let domain = get_s(self.fields.domain);
            let description = get_s(self.fields.description);
            let body = get_s(self.fields.body);
            let fetched_at = get_s(self.fields.fetched_at);

            let snippet_html = snippet_gen
                .as_ref()
                .map(|sg| sg.snippet_from_doc(&doc).to_html())
                .unwrap_or_default();
            let snippet = if !snippet_html.is_empty() {
                strip_snippet_tags(&snippet_html)
            } else if !description.is_empty() {
                description.clone()
            } else {
                truncate_chars(&body, 220)
            };

            hits.push(SearchHit {
                score,
                url,
                domain,
                title,
                description,
                snippet,
                snippet_html,
                body: include_body.then_some(body),
                fetched_at,
            });
        }

        Ok(SearchResponse {
            query: raw_query.to_string(),
            total: hits.len(),
            elapsed_ms: start.elapsed().as_secs_f64() * 1000.0,
            hits,
        })
    }
}

#[derive(Clone)]
struct IndexedDocInput {
    url: String,
    title: String,
    description: String,
    body: String,
    fetched_at: String,
}

struct SearchHit {
    score: f32,
    url: String,
    domain: String,
    title: String,
    description: String,
    snippet: String,
    snippet_html: String,
    body: Option<String>,
    fetched_at: String,
}

struct SearchResponse {
    query: String,
    total: usize,
    elapsed_ms: f64,
    hits: Vec<SearchHit>,
}

struct ExtractedPage {
    url: String,
    status: u16,
    content_type: String,
    title: String,
    description: String,
    text: String,
    links: Vec<String>,
}

async fn fetch_and_extract_page(
    raw_url: &str,
    user_agent: &str,
) -> Result<ExtractedPage, String> {
    let headers = vec![
        ("user-agent".to_string(), user_agent.to_string()),
        (
            "accept".to_string(),
            "text/html,application/xhtml+xml,text/plain,application/json;q=0.9,*/*;q=0.8"
                .to_string(),
        ),
    ];
    let resp = send_http_request(raw_url, "GET", &headers, &[])
        .await
        .map_err(|e| format!("HTTP fetch '{raw_url}' failed: {e}"))?;

    let ctype = resp
        .headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("content-type"))
        .map(|(_, v)| v.clone())
        .unwrap_or_else(|| "text/html".to_string());
    let final_url = raw_url.to_string();
    let raw_html = String::from_utf8_lossy(&resp.body).into_owned();
    let parsed = parse_html_document(&raw_html, &final_url);

    Ok(ExtractedPage {
        url: final_url,
        status: resp.status,
        content_type: ctype,
        title: parsed.title,
        description: parsed.description,
        text: parsed.text,
        links: parsed.links,
    })
}

struct ParsedHtml {
    title: String,
    description: String,
    text: String,
    links: Vec<String>,
}

fn parse_html_document(html: &str, base_url: &str) -> ParsedHtml {
    let base = url::Url::parse(base_url).ok();
    let mut title = String::new();
    let mut description = String::new();
    let mut text = String::new();
    let mut links = Vec::new();
    let mut seen_links = HashSet::new();

    let lower = html.to_ascii_lowercase();
    let bytes = html.as_bytes();
    let mut i = 0;
    let len = bytes.len();
    let mut skip_depth_tag: Option<&'static str> = None;

    while i < len {
        if bytes[i] == b'<' {
            let Some(gt_rel) = html[i..].find('>') else {
                break;
            };
            let tag_raw = &html[i + 1..i + gt_rel];
            let tag_low = &lower[i + 1..i + gt_rel];
            let trimmed_low = tag_low.trim();

            if let Some(skip) = skip_depth_tag {
                if trimmed_low.starts_with('/') && trimmed_low[1..].trim_start().starts_with(skip) {
                    skip_depth_tag = None;
                }
                i += gt_rel + 1;
                continue;
            }

            if trimmed_low.starts_with("!--") {
                if let Some(end_c) = html[i + 4..].find("-->") {
                    i = i + 4 + end_c + 3;
                    continue;
                }
            }

            let tag_name = trimmed_low
                .trim_start_matches('/')
                .split(|c: char| c.is_whitespace() || c == '/')
                .next()
                .unwrap_or("");

            if !trimmed_low.starts_with('/') {
                match tag_name {
                    "script" => skip_depth_tag = Some("script"),
                    "style" => skip_depth_tag = Some("style"),
                    "noscript" => skip_depth_tag = Some("noscript"),
                    "title" if title.is_empty() => {
                        if let Some(close_rel) = lower[i + gt_rel + 1..].find("</title>") {
                            title = decode_html_entities(
                                html[i + gt_rel + 1..i + gt_rel + 1 + close_rel].trim(),
                            );
                        }
                    }
                    "meta" if description.is_empty() => {
                        let name_attr = extract_html_attr(tag_raw, "name")
                            .or_else(|| extract_html_attr(tag_raw, "property"))
                            .map(|s| s.to_ascii_lowercase());
                        if matches!(
                            name_attr.as_deref(),
                            Some("description" | "og:description")
                        ) {
                            if let Some(content) = extract_html_attr(tag_raw, "content") {
                                description = decode_html_entities(content.trim());
                            }
                        }
                    }
                    "a" => {
                        if let Some(href) = extract_html_attr(tag_raw, "href") {
                            let h = decode_html_entities(href.trim());
                            if !h.is_empty() && !h.starts_with('#') && !h.starts_with("javascript:") {
                                let resolved = base
                                    .as_ref()
                                    .and_then(|b| b.join(&h).ok())
                                    .map(|u| u.to_string())
                                    .unwrap_or(h);
                                if seen_links.insert(resolved.clone()) {
                                    links.push(resolved);
                                }
                            }
                        }
                    }
                    _ => {}
                }
                if matches!(
                    tag_name,
                    "p" | "div" | "br" | "li" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "tr" | "section" | "article"
                ) && !text.ends_with(' ')
                {
                    text.push(' ');
                }
            }
            i += gt_rel + 1;
        } else {
            let next_lt = html[i..].find('<').map_or(len, |rel| i + rel);
            if skip_depth_tag.is_none() {
                let chunk = decode_html_entities(&html[i..next_lt]);
                for word in chunk.split_whitespace() {
                    if !text.is_empty() && !text.ends_with(' ') {
                        text.push(' ');
                    }
                    text.push_str(word);
                }
            }
            i = next_lt;
        }
    }

    ParsedHtml {
        title: title.trim().to_string(),
        description: description.trim().to_string(),
        text: text.trim().to_string(),
        links,
    }
}

fn extract_html_attr(tag_body: &str, attr_name: &str) -> Option<String> {
    let low = tag_body.to_ascii_lowercase();
    let needle = format!("{attr_name}=");
    let pos = low.find(&needle)?;
    let rest = &tag_body[pos + needle.len()..].trim_start();
    if let Some(after_q) = rest.strip_prefix('"') {
        let end = after_q.find('"')?;
        return Some(after_q[..end].to_string());
    }
    if let Some(after_q) = rest.strip_prefix('\'') {
        let end = after_q.find('\'')?;
        return Some(after_q[..end].to_string());
    }
    let end = rest.find(|c: char| c.is_whitespace() || c == '>').unwrap_or(rest.len());
    Some(rest[..end].to_string())
}

fn decode_html_entities(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < s.len() {
        if s.as_bytes()[i] == b'&' {
            if let Some(semi) = s[i..].find(';') {
                if semi > 1 && semi <= 10 {
                    let ent = &s[i + 1..i + semi];
                    let rep = match ent {
                        "amp" => Some('&'),
                        "lt" => Some('<'),
                        "gt" => Some('>'),
                        "quot" => Some('"'),
                        "apos" => Some('\''),
                        "nbsp" => Some(' '),
                        "#39" => Some('\''),
                        _ if ent.starts_with("#x") || ent.starts_with("#X") => {
                            u32::from_str_radix(&ent[2..], 16).ok().and_then(char::from_u32)
                        }
                        _ if ent.starts_with('#') => ent[1..].parse::<u32>().ok().and_then(char::from_u32),
                        _ => None,
                    };
                    if let Some(ch) = rep {
                        out.push(ch);
                        i += semi + 1;
                        continue;
                    }
                }
            }
        }
        let ch = s[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn strip_snippet_tags(s: &str) -> String {
    s.replace("<b>", "").replace("</b>", "")
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    let mut it = s.chars();
    let out: String = it.by_ref().take(max_chars).collect();
    if it.next().is_some() {
        format!("{out}...")
    } else {
        out
    }
}

fn parse_ddg_html_results(html: &str, base_url: &str) -> Vec<IndexedDocInput> {
    let mut docs = Vec::new();
    let lower = html.to_ascii_lowercase();
    let mut pos = 0;
    while let Some(a_rel) = lower[pos..].find("result__a") {
        let a_idx = pos + a_rel;
        let tag_start = html[..a_idx].rfind('<').unwrap_or(a_idx);
        let Some(gt_rel) = html[tag_start..].find('>') else {
            break;
        };
        let tag = &html[tag_start + 1..tag_start + gt_rel];
        let href = extract_html_attr(tag, "href").unwrap_or_default();
        let after_gt = tag_start + gt_rel + 1;
        let close_a = lower[after_gt..].find("</a>").map_or(after_gt, |r| after_gt + r);
        let title_raw = &html[after_gt..close_a];
        let title = strip_any_tags(&decode_html_entities(title_raw)).trim().to_string();

        let snip_window_end = (close_a + 1200).min(html.len());
        let snippet = if let Some(s_rel) = lower[close_a..snip_window_end].find("result__snippet") {
            let s_idx = close_a + s_rel;
            let s_gt = html[s_idx..].find('>').map_or(s_idx, |r| s_idx + r + 1);
            let s_end = lower[s_gt..].find("</").map_or(s_gt, |r| s_gt + r);
            strip_any_tags(&decode_html_entities(&html[s_gt..s_end]))
                .trim()
                .to_string()
        } else {
            String::new()
        };

        let mut clean_url = decode_html_entities(&href);
        if clean_url.contains("uddg=") {
            if let Ok(parsed) = url::Url::parse(&format!("https://duckduckgo.com{clean_url}")) {
                for (k, v) in parsed.query_pairs() {
                    if k == "uddg" {
                        clean_url = v.into_owned();
                        break;
                    }
                }
            }
        } else if clean_url.starts_with('/') {
            if let Ok(b) = url::Url::parse(base_url) {
                if let Ok(u) = b.join(&clean_url) {
                    clean_url = u.to_string();
                }
            }
        }

        if !clean_url.is_empty() && !title.is_empty() {
            docs.push(IndexedDocInput {
                url: clean_url,
                title,
                description: snippet.clone(),
                body: snippet,
                fetched_at: now_iso_approx(),
            });
        }
        pos = close_a;
    }
    docs
}

fn strip_any_tags(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    for ch in s.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out
}

fn now_iso_approx() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    secs.to_string()
}

fn search_response_to_js(vm: &JsVm, resp: &SearchResponse) -> Result<JsValue, JsValue> {
    let out = vm.create_object();
    vm.set_str(out, "query", &resp.query)?;
    vm.set(out, "total", vm.number(resp.total as f64))?;
    vm.set(out, "elapsedMs", vm.number(resp.elapsed_ms))?;

    let mut js_hits = Vec::with_capacity(resp.hits.len());
    for h in &resp.hits {
        let item = vm.create_object();
        vm.set(item, "score", vm.number(f64::from(h.score)))?;
        vm.set_str(item, "url", &h.url)?;
        vm.set_str(item, "domain", &h.domain)?;
        vm.set_str(item, "title", &h.title)?;
        vm.set_str(item, "description", &h.description)?;
        vm.set_str(item, "snippet", &h.snippet)?;
        vm.set_str(item, "snippetHtml", &h.snippet_html)?;
        vm.set_str(item, "fetchedAt", &h.fetched_at)?;
        if let Some(ref b) = h.body {
            vm.set_str(item, "body", b)?;
        }
        js_hits.push(item);
    }
    vm.set(out, "hits", vm.create_array(&js_hits))?;
    Ok(out)
}

fn doc_input_from_js(vm: &JsVm, val: JsValue) -> Result<IndexedDocInput, JsValue> {
    if !val.is_object_like() {
        return Err(vm.create_error(ErrorKind::TypeError, "Document must be an object", None));
    }
    let get_s = |k: &str| {
        vm.get(val, k)
            .ok()
            .filter(|v| !v.is_nullish())
            .and_then(|v| vm.to_utf8(v).ok())
            .unwrap_or_default()
    };
    Ok(IndexedDocInput {
        url: get_s("url"),
        title: get_s("title"),
        description: get_s("description"),
        body: get_s("body"),
        fetched_at: {
            let f = get_s("fetchedAt");
            if f.is_empty() { now_iso_approx() } else { f }
        },
    })
}

fn build_index_object(vm: &JsVm, state: Rc<RefCell<SearchIndexState>>) -> Result<JsValue, JsValue> {
    let idx_obj = vm.create_object();

    let s_add = state.clone();
    vm.set_method(idx_obj, "addDocument", 1, move |vm, _, args| {
        let doc_val = args.first().copied().unwrap_or_else(JsValue::undefined);
        let doc = doc_input_from_js(vm, doc_val)?;
        s_add
            .borrow_mut()
            .upsert_doc(&doc)
            .map_err(|e| vm.create_error(ErrorKind::Error, &e, None))?;
        Ok(vm.undefined())
    })?;

    let s_add_many = state.clone();
    vm.set_method(idx_obj, "addDocuments", 1, move |vm, _, args| {
        let arr = args.first().copied().unwrap_or_else(JsValue::undefined);
        if arr.kind() != eno_js::ValueKind::Array {
            return vm.throw_type_error("addDocuments requires an array of documents");
        }
        let len = vm.array_len(arr).unwrap_or(0);
        let mut st = s_add_many.borrow_mut();
        for i in 0..len {
            let doc = doc_input_from_js(vm, vm.get_index(arr, i as u32)?)?;
            st.upsert_doc(&doc)
                .map_err(|e| vm.create_error(ErrorKind::Error, &e, None))?;
        }
        Ok(vm.number(len as f64))
    })?;

    let s_del = state.clone();
    vm.set_method(idx_obj, "deleteByUrl", 1, move |vm, _, args| {
        let url_s = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        s_del
            .borrow_mut()
            .delete_url(&url_s)
            .map_err(|e| vm.create_error(ErrorKind::Error, &e, None))?;
        Ok(vm.undefined())
    })?;

    let s_close = state.clone();
    vm.set_method(idx_obj, "close", 0, move |vm, _, _| {
        s_close.borrow_mut().close();
        Ok(vm.undefined())
    })?;

    let s_commit = state.clone();
    vm.set_method(idx_obj, "commit", 0, move |vm, _, _| {
        s_commit
            .borrow_mut()
            .commit()
            .map_err(|e| vm.create_error(ErrorKind::Error, &e, None))?;
        Ok(vm.undefined())
    })?;

    let s_doc_count = state.clone();
    vm.set_method(idx_obj, "docCount", 0, move |vm, _, _| {
        let count = s_doc_count.borrow().reader.searcher().num_docs();
        Ok(vm.number(count as f64))
    })?;

    let s_search = state.clone();
    vm.set_method(idx_obj, "search", 1, move |vm, _, args| {
        let q = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let opts = args.get(1).copied().unwrap_or_else(JsValue::undefined);
        let limit = opts
            .is_object_like()
            .then(|| vm.get(opts, "limit").ok().and_then(|v| v.as_f64()))
            .flatten()
            .map_or(10usize, |n| (n as usize).max(1));
        let include_body = opts
            .is_object_like()
            .then(|| vm.get(opts, "includeBody").ok().is_some_and(|v| v.to_bool()))
            .unwrap_or(false);
        let resp = s_search
            .borrow()
            .search(&q, limit, include_body)
            .map_err(|e| vm.create_error(ErrorKind::Error, &e, None))?;
        search_response_to_js(vm, &resp)
    })?;

    let s_crawl = state;
    vm.set_method(idx_obj, "crawl", 1, move |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let mut seeds = Vec::new();
        let first = args.first().copied().unwrap_or_else(JsValue::undefined);
        if first.kind() == eno_js::ValueKind::Array {
            let len = vm.array_len(first).unwrap_or(0);
            for i in 0..len {
                seeds.push(vm.to_utf8(vm.get_index(first, i as u32)?)?);
            }
        } else {
            seeds.push(vm.to_utf8(first)?);
        }

        let opts = args.get(1).copied().unwrap_or_else(JsValue::undefined);
        let max_depth = opts
            .is_object_like()
            .then(|| vm.get(opts, "maxDepth").ok().and_then(|v| v.as_f64()))
            .flatten()
            .map_or(1usize, |n| n as usize);
        let max_pages = opts
            .is_object_like()
            .then(|| vm.get(opts, "maxPages").ok().and_then(|v| v.as_f64()))
            .flatten()
            .map_or(20usize, |n| (n as usize).max(1));
        let same_domain = opts
            .is_object_like()
            .then(|| {
                vm.get(opts, "sameDomain")
                    .ok()
                    .filter(|v| !v.is_undefined())
                    .map(|v| v.to_bool())
            })
            .flatten()
            .unwrap_or(true);
        let user_agent = opts
            .is_object_like()
            .then(|| {
                vm.get(opts, "userAgent")
                    .ok()
                    .filter(|v| !v.is_nullish())
                    .and_then(|v| vm.to_utf8(v).ok())
            })
            .flatten()
            .unwrap_or_else(|| "EnoWebSearch/0.1".to_string());

        let state_ref = s_crawl.clone();
        spawn_api_promise(vm, &host, async move {
            let crawled = crawl_pages_bfs(seeds, max_depth, max_pages, same_domain, &user_agent).await?;
            let mut count = 0usize;
            {
                let mut st = state_ref.borrow_mut();
                for page in &crawled {
                    st.upsert_doc(&IndexedDocInput {
                        url: page.url.clone(),
                        title: page.title.clone(),
                        description: page.description.clone(),
                        body: page.text.clone(),
                        fetched_at: now_iso_approx(),
                    })?;
                    count += 1;
                }
                st.commit()?;
            }
            Ok(move |vm: &JsVm| {
                let res = vm.create_object();
                vm.set(res, "indexedCount", vm.number(count as f64))?;
                let mut page_vals = Vec::with_capacity(crawled.len());
                for p in crawled {
                    let po = vm.create_object();
                    vm.set_str(po, "url", &p.url)?;
                    vm.set(po, "status", vm.int32(i32::from(p.status)))?;
                    vm.set_str(po, "title", &p.title)?;
                    page_vals.push(po);
                }
                vm.set(res, "pages", vm.create_array(&page_vals))?;
                Ok(res)
            })
        })
    })?;

    Ok(idx_obj)
}

async fn crawl_pages_bfs(
    seeds: Vec<String>,
    max_depth: usize,
    max_pages: usize,
    same_domain: bool,
    user_agent: &str,
) -> Result<Vec<ExtractedPage>, String> {
    let mut allowed_hosts = HashSet::new();
    for s in &seeds {
        if let Ok(u) = url::Url::parse(s) {
            if let Some(h) = u.host_str() {
                allowed_hosts.insert(h.to_string());
            }
        }
    }

    let mut visited = HashSet::new();
    let mut queue = VecDeque::new();
    for s in seeds {
        if visited.insert(s.clone()) {
            queue.push_back((s, 0usize));
        }
    }

    let mut results = Vec::new();
    while let Some((url, depth)) = queue.pop_front() {
        if results.len() >= max_pages {
            break;
        }
        let Ok(page) = fetch_and_extract_page(&url, user_agent).await else {
            continue;
        };
        if depth + 1 < max_depth {
            for link in &page.links {
                if visited.len() >= max_pages * 3 {
                    break;
                }
                if same_domain {
                    let ok_host = url::Url::parse(link)
                        .ok()
                        .and_then(|u| u.host_str().map(|h| allowed_hosts.contains(h)))
                        .unwrap_or(false);
                    if !ok_host {
                        continue;
                    }
                }
                if visited.insert(link.clone()) {
                    queue.push_back((link.clone(), depth + 1));
                }
            }
        }
        results.push(page);
    }

    Ok(results)
}

pub fn register_eno_websearch(vm: &JsVm) -> Result<JsValue, JsValue> {
    let obj = vm.create_object();

    // createIndex(pathOrOpts?) -> SearchIndex (in-memory RAM directory if no path passed)
    vm.set_method(obj, "createIndex", 0, |vm, _, args| {
        let dir_opt: Option<String> = match args.first().copied() {
            None => None,
            Some(v) if v.is_nullish() => None,
            Some(v) if v.is_object_like() => vm
                .get(v, "path")
                .ok()
                .filter(|p| !p.is_nullish())
                .and_then(|p| vm.to_utf8(p).ok()),
            Some(v) => Some(vm.to_utf8(v)?),
        };
        let state = SearchIndexState::open(dir_opt.as_deref().map(Path::new))
            .map_err(|e| vm.create_error(ErrorKind::Error, &e, None))?;
        build_index_object(vm, Rc::new(RefCell::new(state)))
    })?;

    // fetchPage(url, opts?) -> Promise<{ url, status, contentType, title, description, text, links }>
    vm.set_method(obj, "fetchPage", 1, |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let url_s = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let opts = args.get(1).copied().unwrap_or_else(JsValue::undefined);
        let ua = opts
            .is_object_like()
            .then(|| {
                vm.get(opts, "userAgent")
                    .ok()
                    .filter(|v| !v.is_nullish())
                    .and_then(|v| vm.to_utf8(v).ok())
            })
            .flatten()
            .unwrap_or_else(|| "EnoWebSearch/0.1".to_string());

        spawn_api_promise(vm, &host, async move {
            let page = fetch_and_extract_page(&url_s, &ua).await?;
            Ok(move |vm: &JsVm| {
                let out = vm.create_object();
                vm.set_str(out, "url", &page.url)?;
                vm.set(out, "status", vm.int32(i32::from(page.status)))?;
                vm.set_str(out, "contentType", &page.content_type)?;
                vm.set_str(out, "title", &page.title)?;
                vm.set_str(out, "description", &page.description)?;
                vm.set_str(out, "text", &page.text)?;
                let links: Vec<JsValue> = page.links.iter().map(|l| vm.string(l)).collect();
                vm.set(out, "links", vm.create_array(&links))?;
                Ok(out)
            })
        })
    })?;

    // search(query, opts?) -> Promise<SearchResponse>
    // Supports searching provided `urls`, `documents`, OR live web provider (DuckDuckGo HTML / custom `endpoint`)
    // and ranks/highlights everything through Tantivy BM25.
    vm.set_method(obj, "search", 1, |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let query = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let opts = args.get(1).copied().unwrap_or_else(JsValue::undefined);

        let limit = opts
            .is_object_like()
            .then(|| vm.get(opts, "limit").ok().and_then(|v| v.as_f64()))
            .flatten()
            .map_or(10usize, |n| (n as usize).max(1));
        let include_body = opts
            .is_object_like()
            .then(|| vm.get(opts, "includeBody").ok().is_some_and(|v| v.to_bool()))
            .unwrap_or(false);
        let max_depth = opts
            .is_object_like()
            .then(|| vm.get(opts, "maxDepth").ok().and_then(|v| v.as_f64()))
            .flatten()
            .map_or(1usize, |n| n as usize);
        let user_agent = opts
            .is_object_like()
            .then(|| {
                vm.get(opts, "userAgent")
                    .ok()
                    .filter(|v| !v.is_nullish())
                    .and_then(|v| vm.to_utf8(v).ok())
            })
            .flatten()
            .unwrap_or_else(|| "EnoWebSearch/0.1".to_string());
        let endpoint = opts
            .is_object_like()
            .then(|| {
                vm.get(opts, "endpoint")
                    .ok()
                    .filter(|v| !v.is_nullish())
                    .and_then(|v| vm.to_utf8(v).ok())
            })
            .flatten();

        let mut docs = Vec::new();
        if opts.is_object_like() {
            if let Ok(arr) = vm.get(opts, "documents") {
                if arr.kind() == eno_js::ValueKind::Array {
                    let len = vm.array_len(arr).unwrap_or(0);
                    for i in 0..len {
                        docs.push(doc_input_from_js(vm, vm.get_index(arr, i as u32)?)?);
                    }
                }
            }
        }

        let mut urls = Vec::new();
        if opts.is_object_like() {
            if let Ok(arr) = vm.get(opts, "urls") {
                if arr.kind() == eno_js::ValueKind::Array {
                    let len = vm.array_len(arr).unwrap_or(0);
                    for i in 0..len {
                        urls.push(vm.to_utf8(vm.get_index(arr, i as u32)?)?);
                    }
                }
            }
        }

        let fetch_content = opts
            .is_object_like()
            .then(|| vm.get(opts, "fetchContent").ok().is_some_and(|v| v.to_bool()))
            .unwrap_or(false);

        spawn_api_promise(vm, &host, async move {
            let mut state = SearchIndexState::open(None)?;

            for d in &docs {
                state.upsert_doc(d)?;
            }

            if !urls.is_empty() {
                let crawled =
                    crawl_pages_bfs(urls, max_depth, limit.max(20), true, &user_agent).await?;
                for p in crawled {
                    state.upsert_doc(&IndexedDocInput {
                        url: p.url,
                        title: p.title,
                        description: p.description,
                        body: p.text,
                        fetched_at: now_iso_approx(),
                    })?;
                }
            } else if docs.is_empty() {
                // Live web search mode via DuckDuckGo HTML or custom search endpoint
                let encoded: String = url::form_urlencoded::byte_serialize(query.as_bytes()).collect();
                let search_url = endpoint
                    .unwrap_or_else(|| format!("https://html.duckduckgo.com/html/?q={encoded}"));
                let headers = vec![("user-agent".to_string(), user_agent.clone())];
                let resp = send_http_request(&search_url, "GET", &headers, &[])
                    .await
                    .map_err(|e| format!("Web search request failed: {e}"))?;

                let html = String::from_utf8_lossy(&resp.body);
                let mut web_docs = parse_ddg_html_results(&html, &search_url);
                if fetch_content {
                    for d in web_docs.iter_mut().take(limit.min(8)) {
                        if let Ok(p) = fetch_and_extract_page(&d.url, &user_agent).await {
                            if !p.text.is_empty() {
                                d.body = p.text;
                            }
                            if d.description.is_empty() && !p.description.is_empty() {
                                d.description = p.description;
                            }
                        }
                    }
                }
                for d in &web_docs {
                    state.upsert_doc(d)?;
                }
            }

            state.commit()?;
            let resp = state.search(&query, limit, include_body)?;
            Ok(move |vm: &JsVm| search_response_to_js(vm, &resp))
        })
    })?;

    Ok(obj)
}
