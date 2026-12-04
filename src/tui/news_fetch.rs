use super::{NewsItem, TuiEvent};
use std::time::Duration;
use tokio::sync::mpsc;

const CRITICAL_WORDS: &[&str] = &[
    "manual intervention",
    "requires intervention",
    "breaking change",
    "filesystem",
    "pacman",
    "keyring",
    "glibc",
];

fn news_user_agent() -> String {
    format!("haj/{}", env!("CARGO_PKG_VERSION"))
}

fn decode_html(s: &str) -> String {
    s.replace("&gt;", ">")
        .replace("&lt;", "<")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&nbsp;", " ")
        .replace("&amp;", "&")
}

fn extract_tag_content<'a>(item: &'a str, tag: &str, end_tag: &str) -> &'a str {
    let Some(start) = item.find(tag) else {
        return "";
    };
    let rest = &item[start + tag.len()..];
    let Some(end) = rest.find(end_tag) else {
        return "";
    };
    &rest[..end]
}

fn extract_div_inner(html: &str, marker: &str) -> Option<String> {
    let marker_idx = html.find(marker)?;
    let start = marker_idx + marker.len();
    let mut pos = start;
    let mut depth = 1usize;

    while depth > 0 {
        let rest = &html[pos..];
        let next_open = rest.find("<div").filter(|&i| {
            matches!(
                rest.as_bytes().get(i + 4),
                Some(b'>' | b' ' | b'\t' | b'\r' | b'\n')
            )
        });
        let next_close = rest.find("</div>");

        match (next_open, next_close) {
            (Some(open_i), Some(close_i)) if open_i < close_i => {
                depth += 1;
                pos += open_i + 4;
            }
            (_, Some(close_i)) => {
                depth -= 1;
                if depth == 0 {
                    return Some(html[start..pos + close_i].to_string());
                }
                pos += close_i + 6;
            }
            _ => return None,
        }
    }
    None
}

fn html_to_readable_text(raw: &str) -> String {
    let mut desc = raw
        .replace("<![CDATA[", "")
        .replace("]]>", "")
        .replace("<p>", "")
        .replace("</p>", "\n\n")
        .replace("<li>", "• ")
        .replace("</li>", "\n")
        .replace("<ul>", "")
        .replace("</ul>", "\n")
        .replace("<br>", "\n")
        .replace("<br/>", "\n")
        .replace("<br />", "\n");

    while let Some(start) = desc.find('<') {
        if let Some(end) = desc[start..].find('>') {
            let tag = &desc[start..=start + end];
            if tag == "<code>" || tag == "</code>" {
                desc.replace_range(
                    start..=start + end,
                    if tag == "<code>" {
                        "[[CODE_START]]"
                    } else {
                        "[[CODE_END]]"
                    },
                );
            } else {
                desc.replace_range(start..=start + end, "");
            }
        } else {
            break;
        }
    }

    decode_html(&desc)
        .replace("[[CODE_START]]", "<code>")
        .replace("[[CODE_END]]", "</code>")
}

fn parse_arch_xml(xml: &str) -> Vec<NewsItem> {
    let mut items = Vec::new();
    let mut search_idx = 0;

    while let Some(item_start) = xml[search_idx..].find("<item>") {
        let absolute_start = search_idx + item_start;
        let Some(item_end) = xml[absolute_start..].find("</item>") else {
            break;
        };
        let item_str = &xml[absolute_start..absolute_start + item_end];

        let title = decode_html(extract_tag_content(item_str, "<title>", "</title>"));
        let link = extract_tag_content(item_str, "<link>", "</link>");
        let pub_date = extract_tag_content(item_str, "<pubDate>", "</pubDate>");
        let raw_desc = extract_tag_content(item_str, "<description>", "</description>");
        let desc = if raw_desc.contains("<![CDATA[") {
            html_to_readable_text(raw_desc)
        } else {
            html_to_readable_text(&decode_html(raw_desc))
        };

        let title_lower = title.to_lowercase();
        let desc_lower = desc.to_lowercase();
        let is_crit = CRITICAL_WORDS
            .iter()
            .any(|&w| title_lower.contains(w) || desc_lower.contains(w));

        if !title.trim().is_empty() {
            items.push(NewsItem {
                title: title.trim().to_string(),
                link: link.trim().to_string(),
                pub_date: pub_date.trim().to_string(),
                description: desc,
                is_critical: is_crit,
            });
        }
        search_idx = absolute_start + item_end + 7;
    }
    items
}

pub fn fetch_article_body(tx: mpsc::Sender<TuiEvent>, link: String) {
    tokio::spawn(async move {
        let client = reqwest::Client::builder()
            .user_agent(news_user_agent())
            .timeout(Duration::from_secs(10))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());

        if let Ok(resp) = client.get(&link).send().await
            && resp.status().is_success()
            && let Ok(html) = resp.text().await
            && let Some(raw_div) = extract_div_inner(&html, "class=\"article-content\">")
        {
            let desc = html_to_readable_text(&raw_div);
            let _ = tx.send(TuiEvent::NewsBodyFetched(link, desc)).await;
        }
    });
}

pub fn fetch_arch_news(tx: mpsc::Sender<TuiEvent>, page: usize) {
    tokio::spawn(async move {
        let client = reqwest::Client::builder()
            .user_agent(news_user_agent())
            .timeout(Duration::from_secs(10))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());

        let home = std::env::var("HOME")
            .map(std::path::PathBuf::from)
            .unwrap_or_default();
        let cache_path = home.join(".cache/haj/news.json");

        let mut items = Vec::new();
        if page == 1
            && let Ok(resp) = client.get("https://archlinux.org/feeds/news/").send().await
            && resp.status().is_success()
            && let Ok(xml) = resp.text().await
        {
            items = parse_arch_xml(&xml);
        }

        let url = format!("https://archlinux.org/news/?page={page}");
        let mut parsed_total = None;
        let mut fetched_any = !items.is_empty();
        if let Ok(resp_idx) = client.get(&url).send().await
            && resp_idx.status().is_success()
            && let Ok(html_idx) = resp_idx.text().await
        {
            fetched_any = true;
            if let Some(idx) = html_idx.find(" news items") {
                let slice = &html_idx[..idx];
                let num_str: String = slice
                    .chars()
                    .rev()
                    .take_while(char::is_ascii_digit)
                    .collect();
                let num_str: String = num_str.chars().rev().collect();
                if let Ok(total) = num_str.parse::<usize>() {
                    parsed_total = Some(total);
                }
            }

            let new_items = {
                let mut parsed_items = Vec::new();
                let mut current_html = html_idx.as_str();
                while let Some(tr_start) = current_html.find("<tr>") {
                    current_html = &current_html[tr_start + 4..];
                    if let Some(tr_end) = current_html.find("</tr>") {
                        let tr_content = &current_html[..tr_end];
                        current_html = &current_html[tr_end + 5..];

                        let mut tds = Vec::new();
                        let mut tr_search = tr_content;
                        while let Some(td_start) = tr_search.find("<td>") {
                            tr_search = &tr_search[td_start + 4..];
                            if let Some(td_end) = tr_search.find("</td>") {
                                tds.push(&tr_search[..td_end]);
                                tr_search = &tr_search[td_end + 5..];
                            } else {
                                break;
                            }
                        }

                        if tds.len() >= 2 {
                            let date_str = tds[0].trim().to_string();
                            let td1 = tds[1];
                            if let Some(href_start) = td1.find("href=\"") {
                                let href_rest = &td1[href_start + 6..];
                                if let Some(href_end) = href_rest.find('"') {
                                    let path = &href_rest[..href_end];
                                    let link = format!("https://archlinux.org{path}");

                                    if let Some(title_start) = href_rest.find('>') {
                                        let title_rest = &href_rest[title_start + 1..];
                                        if let Some(title_end) = title_rest.find("</a>") {
                                            let title = decode_html(title_rest[..title_end].trim());

                                            if !items.iter().any(|item| item.link == link) {
                                                let pub_date = if let Ok(dt) =
                                                    chrono::NaiveDate::parse_from_str(
                                                        &date_str, "%Y-%m-%d",
                                                    ) {
                                                    dt.and_hms_opt(0, 0, 0).map_or_else(
                                                        || date_str.clone(),
                                                        |dt_time| {
                                                            dt_time
                                                                .format(
                                                                    "%a, %d %b %Y 00:00:00 +0000",
                                                                )
                                                                .to_string()
                                                        },
                                                    )
                                                } else {
                                                    date_str.clone()
                                                };

                                                let title_lower = title.to_lowercase();
                                                let is_crit = CRITICAL_WORDS
                                                    .iter()
                                                    .any(|&w| title_lower.contains(w));

                                                parsed_items.push(NewsItem {
                                                    title,
                                                    link,
                                                    pub_date,
                                                    description: "loading article content..."
                                                        .to_string(),
                                                    is_critical: is_crit,
                                                });
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    } else {
                        break;
                    }
                }
                parsed_items
            };

            for fetched_item in new_items {
                if !items.iter().any(|item| item.link == fetched_item.link) {
                    items.push(fetched_item);
                }
            }
        }

        if fetched_any {
            let mut cached_items = Vec::new();
            if let Ok(data) = tokio::fs::read_to_string(&cache_path).await
                && let Ok(parsed) = serde_json::from_str::<Vec<NewsItem>>(&data)
            {
                cached_items = parsed;
            }

            for fetched_item in items {
                if let Some(pos) = cached_items
                    .iter()
                    .position(|x| x.link == fetched_item.link)
                {
                    let mut cached_item = cached_items[pos].clone();
                    if fetched_item.description != "loading article content..." {
                        cached_item.description = fetched_item.description;
                    }
                    cached_items[pos] = cached_item;
                } else {
                    cached_items.push(fetched_item);
                }
            }

            cached_items.sort_by(|a, b| {
                let da = chrono::DateTime::parse_from_rfc2822(&a.pub_date);
                let db = chrono::DateTime::parse_from_rfc2822(&b.pub_date);
                match (da, db) {
                    (Ok(ta), Ok(tb)) => tb.cmp(&ta),
                    _ => b.pub_date.cmp(&a.pub_date),
                }
            });

            cached_items.truncate(1000);

            if let Ok(cache_data) = serde_json::to_string(&cached_items) {
                if let Some(parent) = cache_path.parent() {
                    let _ = tokio::fs::create_dir_all(parent).await;
                }
                let tmp = cache_path.with_extension(format!("json.tmp-{}", std::process::id()));
                if tokio::fs::write(&tmp, cache_data).await.is_ok() {
                    let _ = tokio::fs::rename(tmp, &cache_path).await;
                }
            }
            let _ = tx
                .send(TuiEvent::NewsFetched(cached_items, "just now".into()))
                .await;
            if let Some(total) = parsed_total {
                let _ = tx.send(TuiEvent::NewsTotalCount(total)).await;
            }
            return;
        }

        if let Ok(data) = tokio::fs::read_to_string(&cache_path).await
            && let Ok(items) = serde_json::from_str::<Vec<NewsItem>>(&data)
        {
            let _ = tx.send(TuiEvent::NewsFetched(items, "cached".into())).await;
            return;
        }
        let _ = tx
            .send(TuiEvent::NewsFetchFailed(
                "failed to fetch arch news".into(),
            ))
            .await;
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_arch_xml_safe_bounds_and_entities() {
        let xml = "<rss><channel><item><title>A &amp; B</title></title><link>https://example.com</link><pubDate>Mon, 01 Dec 2026 00:00:00 +0000</pubDate><description>&lt;p&gt;&amp;lt;pkg&amp;gt; update &lt;code&gt;pacman -Syu&lt;/code&gt;&lt;/p&gt;</description></item></channel></rss>";
        let parsed = parse_arch_xml(xml);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].title, "A & B");
        assert!(parsed[0].description.contains("<code>pacman -Syu</code>"));

        let broken = "<item></title><title>ok</title><link></link><pubDate></pubDate><description></description></item>";
        let parsed_broken = parse_arch_xml(broken);
        assert_eq!(parsed_broken.len(), 1);
        assert_eq!(parsed_broken[0].title, "ok");
    }

    #[test]
    fn test_extract_div_inner_handles_nested_divs() {
        let html = r#"<div class="article-content"><p>hello</p><div class="note">nested</div><p>after</p></div><div>outside</div>"#;
        let inner = extract_div_inner(html, "class=\"article-content\">").unwrap();
        assert!(inner.contains("nested"));
        assert!(inner.contains("after"));
        assert!(!inner.contains("outside"));
    }
}
