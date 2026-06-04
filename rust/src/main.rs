//! FrontDeskSuite Appointment Watcher (Rust port)
//!
//! Watch a FrontDeskSuite booking page (e.g. on `reservation.frontdesksuite.com`)
//! and get notified when appointment slots become available for a given
//! service/location.
//!
//! Mirrors the Python version: it reproduces the booking flow to obtain a valid
//! session, then parses the rendered `TimeSelection` HTML. Slot detection is
//! locale-independent (it keys off the `selectTime(` buttons, not on translated
//! strings).
//!
//! See the repository README for usage.

use std::process::Command;
use std::thread;
use std::time::Duration;

use clap::Parser;
use regex::Regex;
use url::Url;

const USER_AGENT: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) \
AppleWebKit/537.36 (KHTML, like Gecko) Chrome/124.0 Safari/537.36";

// ---------------------------------------------------------------------------
// Target
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
struct Target {
    base: String,        // https://reservation.frontdesksuite.com
    tenant_path: String, // /wuppertal/buergerbuero
    page_id: String,
    button_id: String,
    culture: String,
}

impl Target {
    fn landing_url(&self) -> String {
        format!(
            "{}{}/Home/Index?pageId={}&culture={}",
            self.base, self.tenant_path, self.page_id, self.culture
        )
    }
    fn root_url(&self) -> String {
        format!("{}{}/", self.base, self.tenant_path)
    }
    fn index_url(&self) -> String {
        format!(
            "{}{}/Home/Index?pageId={}&culture={}",
            self.base, self.tenant_path, self.page_id, self.culture
        )
    }
    fn start_url(&self) -> String {
        format!(
            "{}{}/ReserveTime/StartReservation?pageId={}&buttonId={}&culture={}",
            self.base, self.tenant_path, self.page_id, self.button_id, self.culture
        )
    }
}

fn parse_target(input: &str) -> Result<Target, String> {
    let u = Url::parse(input).map_err(|e| format!("Not a valid URL: {input} ({e})"))?;
    let host = u.host_str().ok_or("URL has no host")?;
    let base = format!("{}://{}", u.scheme(), host);

    // Tenant path = everything before the FrontDeskSuite controller segment.
    let path = u.path();
    let mut tenant_path = path.to_string();
    for marker in ["/ReserveTime/", "/Home/", "/Appointment/"] {
        if let Some(idx) = path.find(marker) {
            tenant_path = path[..idx].to_string();
            break;
        }
    }
    let tenant_path = tenant_path.trim_end_matches('/').to_string();

    let mut page_id = None;
    let mut button_id = None;
    let mut culture = None;
    for (k, v) in u.query_pairs() {
        match k.to_ascii_lowercase().as_str() {
            "pageid" => page_id = Some(v.to_string()),
            "buttonid" => button_id = Some(v.to_string()),
            "culture" | "uiculture" => {
                if culture.is_none() {
                    culture = Some(v.to_string())
                }
            }
            _ => {}
        }
    }

    let page_id = page_id.filter(|s| !s.is_empty());
    let button_id = button_id.filter(|s| !s.is_empty());
    if page_id.is_none() || button_id.is_none() {
        return Err(
            "URL must contain both pageId and buttonId query parameters.\n\
             Tip: open the booking flow in your browser, pick the service/location,\n\
             and copy the URL of the time-selection page (it contains both IDs)."
                .to_string(),
        );
    }

    Ok(Target {
        base,
        tenant_path,
        page_id: page_id.unwrap(),
        button_id: button_id.unwrap(),
        culture: culture.unwrap_or_else(|| "en".to_string()),
    })
}

// ---------------------------------------------------------------------------
// Parsing (locale-independent)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
struct Day {
    title: String,
    times: Vec<String>,
    free: bool,
}

fn strip_tags_unescape(s: &str) -> String {
    let no_tags = Regex::new(r"<[^>]+>").unwrap().replace_all(s, "");
    unescape_entities(no_tags.trim())
}

fn unescape_entities(s: &str) -> String {
    // Minimal HTML entity unescaping for named + numeric references.
    let numeric = Regex::new(r"&#(x?[0-9A-Fa-f]+);").unwrap();
    let s = numeric.replace_all(s, |c: &regex::Captures| {
        let raw = &c[1];
        let code = if let Some(hex) = raw.strip_prefix('x').or_else(|| raw.strip_prefix('X')) {
            u32::from_str_radix(hex, 16).ok()
        } else {
            raw.parse::<u32>().ok()
        };
        code.and_then(char::from_u32)
            .map(|ch| ch.to_string())
            .unwrap_or_else(|| c[0].to_string())
    });
    s.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&nbsp;", " ")
        .trim()
        .to_string()
}

fn parse_days(html: &str) -> Vec<Day> {
    // Bound the region to the date list so the global selectTime() function
    // definition further down the page is never mistaken for an available slot.
    let start = Regex::new(r#"class="[^"]*date-list[^"]*""#)
        .unwrap()
        .find(html)
        .map(|m| m.start())
        .unwrap_or(0);
    let rest = &html[start..];
    let end = rest
        .find("__RequestVerificationToken")
        .or_else(|| rest.find("</form>"))
        .unwrap_or(rest.len());
    let region = &rest[..end];

    let day_split = Regex::new(r#"<div class="date[^"]*one-queue[^"]*">"#).unwrap();
    let header_re = Regex::new(r"(?s)header-text[^>]*>(.*?)</span>").unwrap();
    let time_re =
        Regex::new(r"(?s)>\s*(\d{1,2}:\d{2}(?:\s*[AaPp]\.?\s*[Mm]\.?)?)\s*<").unwrap();
    let selecttime_arg_re = Regex::new(r"(?s)selectTime\([^,]*,[^,]*,\s*'([^']*)'").unwrap();
    let ws_re = Regex::new(r"\s+").unwrap();

    let mut days = Vec::new();
    // Split returns the preamble first; skip it.
    for seg in day_split.split(region).skip(1) {
        let title = match header_re.captures(seg) {
            Some(c) => strip_tags_unescape(&c[1]),
            None => continue,
        };
        if title.is_empty() {
            continue;
        }
        let has_buttons = seg.contains("selectTime(");
        let mut times: Vec<String> = time_re
            .captures_iter(seg)
            .map(|c| ws_re.replace_all(c[1].trim(), " ").to_string())
            .collect();
        if times.is_empty() && has_buttons {
            times = selecttime_arg_re
                .captures_iter(seg)
                .map(|c| strip_tags_unescape(&c[1]))
                .collect();
        }
        days.push(Day {
            title,
            times,
            free: has_buttons,
        });
    }
    days
}

fn looks_like_flowstate_error(html: &str) -> bool {
    html.contains("FlowState")
        || (html.to_lowercase().contains("session") && html.to_lowercase().contains("expired"))
}

// ---------------------------------------------------------------------------
// HTTP flow
// ---------------------------------------------------------------------------

fn fetch_timeselection_html(target: &Target) -> Result<String, String> {
    let client = reqwest::blocking::Client::builder()
        .user_agent(USER_AGENT)
        .cookie_store(true)
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|e| e.to_string())?;

    // 1) tenant root -> session cookies
    let _ = client.get(target.root_url()).send().map_err(|e| e.to_string())?;
    // 2) category / location page (part of the flow)
    let _ = client.get(target.index_url()).send().map_err(|e| e.to_string())?;
    // 3) start reservation -> rendered TimeSelection
    let resp = client.get(target.start_url()).send().map_err(|e| e.to_string())?;
    let resp = resp.error_for_status().map_err(|e| e.to_string())?;
    resp.text().map_err(|e| e.to_string())
}

struct CheckResult {
    ok: bool,
    total_days: usize,
    free_days: Vec<Day>,
    error: Option<String>,
}

fn check_once(target: &Target) -> CheckResult {
    let page = match fetch_timeselection_html(target) {
        Ok(p) => p,
        Err(e) => {
            return CheckResult {
                ok: false,
                total_days: 0,
                free_days: vec![],
                error: Some(e),
            }
        }
    };
    if looks_like_flowstate_error(&page) && !page.contains("date-list") {
        return CheckResult {
            ok: false,
            total_days: 0,
            free_days: vec![],
            error: Some("FlowState/session error – flow could not be started".to_string()),
        };
    }
    let days = parse_days(&page);
    let free: Vec<Day> = days.iter().filter(|d| d.free).cloned().collect();
    CheckResult {
        ok: true,
        total_days: days.len(),
        free_days: free,
        error: None,
    }
}

// ---------------------------------------------------------------------------
// Notifications
// ---------------------------------------------------------------------------

fn desktop_notify(title: &str, message: &str) {
    let msg = message.replace('"', "'");
    let ttl = title.replace('"', "'");
    if cfg!(target_os = "macos") {
        let _ = Command::new("osascript")
            .arg("-e")
            .arg(format!(
                "display notification \"{msg}\" with title \"{ttl}\" sound name \"Glass\""
            ))
            .status();
    } else {
        let _ = Command::new("notify-send").arg(&ttl).arg(&msg).status();
    }
}

fn run_notify_command(command: &str, days: &[Day], url: &str) {
    let summary = days
        .iter()
        .map(|d| {
            let t = if d.times.is_empty() {
                "?".to_string()
            } else {
                d.times.join(", ")
            };
            format!("{} ({})", d.title, t)
        })
        .collect::<Vec<_>>()
        .join("; ");
    let shell = if cfg!(target_os = "windows") { "cmd" } else { "sh" };
    let flag = if cfg!(target_os = "windows") { "/C" } else { "-c" };
    let _ = Command::new(shell)
        .arg(flag)
        .arg(command)
        .env("FDW_COUNT", days.len().to_string())
        .env("FDW_DAYS", summary)
        .env("FDW_URL", url)
        .status();
}

// ---------------------------------------------------------------------------
// Output
// ---------------------------------------------------------------------------

fn print_result(res: &CheckResult, as_json: bool, quiet: bool) {
    if as_json {
        let free: Vec<serde_json::Value> = res
            .free_days
            .iter()
            .map(|d| serde_json::json!({"title": d.title, "times": d.times}))
            .collect();
        let obj = serde_json::json!({
            "ok": res.ok,
            "error": res.error,
            "total_days": res.total_days,
            "free_days": free,
        });
        println!("{}", obj);
        return;
    }
    if !res.ok {
        eprintln!("Error: {}", res.error.as_deref().unwrap_or("unknown"));
        return;
    }
    if quiet && res.free_days.is_empty() {
        return;
    }
    println!(
        "checked {} day(s), {} with free slots.",
        res.total_days,
        res.free_days.len()
    );
    for d in &res.free_days {
        let times = if d.times.is_empty() {
            "(times available)".to_string()
        } else {
            d.times.join(", ")
        };
        println!("    ✅ {}: {}", d.title, times);
    }
    if res.free_days.is_empty() && !quiet {
        println!("    No free slots.");
    }
}

// ---------------------------------------------------------------------------
// CLI
// ---------------------------------------------------------------------------

#[derive(Parser, Debug)]
#[command(
    name = "frontdesk-watcher",
    about = "Watch a FrontDeskSuite booking page for available appointment slots."
)]
struct Cli {
    /// Booking URL containing pageId and buttonId (copy it from the
    /// time-selection page in your browser).
    url: String,
    /// Keep polling in a loop.
    #[arg(long)]
    watch: bool,
    /// Seconds between checks in --watch mode.
    #[arg(long, default_value_t = 300)]
    interval: u64,
    /// Only print on a hit or error (useful for cron).
    #[arg(long)]
    quiet: bool,
    /// Machine-readable JSON output.
    #[arg(long)]
    json: bool,
    /// Shell command to run on a new opening (env: FDW_COUNT, FDW_DAYS, FDW_URL).
    #[arg(long, value_name = "CMD")]
    notify_command: Option<String>,
    /// Disable desktop notifications.
    #[arg(long)]
    no_desktop_notify: bool,
}

fn watch(cli: &Cli, target: &Target) {
    if !cli.json {
        println!(
            "Watching every {}s. Stop with Ctrl+C.\nBooking page: {}\n",
            cli.interval,
            target.landing_url()
        );
    }
    let mut last_signature: Option<Vec<String>> = None;
    loop {
        let res = check_once(target);
        print_result(&res, cli.json, cli.quiet);
        if res.ok && !res.free_days.is_empty() {
            let mut signature: Vec<String> =
                res.free_days.iter().map(|d| d.title.clone()).collect();
            signature.sort();
            if Some(&signature) != last_signature.as_ref() {
                last_signature = Some(signature);
                let summary = res
                    .free_days
                    .iter()
                    .map(|d| {
                        let t = if d.times.is_empty() {
                            "?".to_string()
                        } else {
                            d.times.join(", ")
                        };
                        format!("{} ({})", d.title, t)
                    })
                    .collect::<Vec<_>>()
                    .join("; ");
                if !cli.json {
                    let bar = "=".repeat(60);
                    println!(
                        "\n{bar}\n🚨 FREE SLOTS FOUND!\n{summary}\nBook now: {}\n{bar}\n",
                        target.landing_url()
                    );
                }
                if !cli.no_desktop_notify {
                    desktop_notify(
                        "Appointment slot free!",
                        &format!(
                            "{} day(s) free - {}",
                            res.free_days.len(),
                            res.free_days[0].title
                        ),
                    );
                }
                if let Some(cmd) = &cli.notify_command {
                    run_notify_command(cmd, &res.free_days, &target.landing_url());
                }
            }
        } else if res.ok {
            last_signature = None;
        }
        thread::sleep(Duration::from_secs(cli.interval));
    }
}

fn main() {
    let cli = Cli::parse();
    let target = match parse_target(&cli.url) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("Error: {e}");
            std::process::exit(2);
        }
    };

    if cli.watch {
        watch(&cli, &target);
        return;
    }

    let res = check_once(&target);
    print_result(&res, cli.json, cli.quiet);
    if !res.ok {
        std::process::exit(2);
    }
    std::process::exit(if res.free_days.is_empty() { 1 } else { 0 });
}

// ---------------------------------------------------------------------------
// Tests (run against the SAME fixtures as the Python suite)
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    const ALL_BOOKED: &str = include_str!("../../tests/fixtures/all_booked.html");
    const ONE_FREE: &str = include_str!("../../tests/fixtures/one_free.html");
    const FLOWSTATE: &str = include_str!("../../tests/fixtures/flowstate_error.html");

    #[test]
    fn parse_wuppertal_url() {
        let t = parse_target(
            "https://reservation.frontdesksuite.com/wuppertal/buergerbuero/\
             ReserveTime/TimeSelection?pageId=PAGE&buttonId=BTN&culture=de",
        )
        .unwrap();
        assert_eq!(t.base, "https://reservation.frontdesksuite.com");
        assert_eq!(t.tenant_path, "/wuppertal/buergerbuero");
        assert_eq!(t.page_id, "PAGE");
        assert_eq!(t.button_id, "BTN");
        assert_eq!(t.culture, "de");
    }

    #[test]
    fn parse_handles_mixed_case_keys() {
        let t = parse_target(
            "https://reservation.frontdesksuite.com/ottawa/client-service-centre/\
             Home/Index?PageId=abc&ButtonId=def&Culture=en",
        )
        .unwrap();
        assert_eq!(t.tenant_path, "/ottawa/client-service-centre");
        assert_eq!(t.page_id, "abc");
        assert_eq!(t.culture, "en");
    }

    #[test]
    fn culture_defaults_to_en() {
        let t = parse_target(
            "https://reservation.frontdesksuite.com/x/y/\
             ReserveTime/TimeSelection?pageId=a&buttonId=b",
        )
        .unwrap();
        assert_eq!(t.culture, "en");
    }

    #[test]
    fn landing_url_built_from_parts() {
        let t = parse_target(
            "https://reservation.frontdesksuite.com/wuppertal/buergerbuero/\
             ReserveTime/TimeSelection?pageId=P&buttonId=B&culture=de",
        )
        .unwrap();
        assert_eq!(
            t.landing_url(),
            "https://reservation.frontdesksuite.com/wuppertal/buergerbuero/\
             Home/Index?pageId=P&culture=de"
        );
    }

    #[test]
    fn missing_ids_error() {
        assert!(parse_target(
            "https://reservation.frontdesksuite.com/x/y/Home/Index?pageId=only"
        )
        .is_err());
        assert!(parse_target("not-a-url").is_err());
    }

    #[test]
    fn all_booked_has_no_free_days() {
        let days = parse_days(ALL_BOOKED);
        assert_eq!(days.len(), 3);
        assert!(days.iter().all(|d| !d.free));
    }

    #[test]
    fn global_selecttime_definition_is_not_a_false_positive() {
        let days = parse_days(ALL_BOOKED);
        let last = days.last().unwrap();
        assert_eq!(last.title, "Dienstag, 9. Juni 2026");
        assert!(!last.free);
    }

    #[test]
    fn one_free_day_detected_with_times() {
        let days = parse_days(ONE_FREE);
        assert_eq!(days.len(), 3);
        let free: Vec<&Day> = days.iter().filter(|d| d.free).collect();
        assert_eq!(free.len(), 1);
        assert_eq!(free[0].title, "Monday, June 8, 2026");
        assert_eq!(
            free[0].times,
            vec!["8:30 AM", "9:00 AM", "1:15 PM"]
        );
    }

    #[test]
    fn booked_neighbours_stay_booked() {
        let days = parse_days(ONE_FREE);
        let free_titles: Vec<&str> = days
            .iter()
            .filter(|d| d.free)
            .map(|d| d.title.as_str())
            .collect();
        assert!(!free_titles.contains(&"Friday, June 5, 2026"));
        assert!(!free_titles.contains(&"Tuesday, June 9, 2026"));
    }

    #[test]
    fn empty_html_yields_no_days() {
        assert!(parse_days("<html><body>nothing</body></html>").is_empty());
    }

    #[test]
    fn flowstate_detection() {
        assert!(looks_like_flowstate_error(FLOWSTATE));
        assert!(!looks_like_flowstate_error(ALL_BOOKED));
    }

    #[test]
    fn entity_unescape_handles_numeric() {
        assert_eq!(strip_tags_unescape("B&#xFC;rger &amp; Co"), "Bürger & Co");
    }
}
