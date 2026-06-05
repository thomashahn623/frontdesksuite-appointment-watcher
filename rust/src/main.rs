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
struct Location {
    name: String,
    times: Vec<String>,
    free: bool,
}

#[derive(Debug, Clone, PartialEq)]
struct Day {
    title: String,
    times: Vec<String>,
    free: bool,
    locations: Vec<Location>,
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

/// Visible HH:MM times in a chunk, falling back to selectTime() arguments.
/// `selectTime`'s 3rd argument may be quoted with single quotes or with
/// HTML-escaped double quotes (&quot;...&quot;); accept both.
fn extract_times(chunk: &str, time_re: &Regex, arg_re: &Regex, ws_re: &Regex) -> Vec<String> {
    let times: Vec<String> = time_re
        .captures_iter(chunk)
        .map(|c| ws_re.replace_all(c[1].trim(), " ").to_string())
        .collect();
    if !times.is_empty() || !chunk.contains("selectTime(") {
        return times;
    }
    arg_re
        .captures_iter(chunk)
        .map(|c| {
            let raw = c
                .get(1)
                .or_else(|| c.get(2))
                .map(|m| m.as_str())
                .unwrap_or("");
            strip_tags_unescape(raw)
        })
        .collect()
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

    // A day block opens with class="date" or class="date one-queue" (but never
    // the hyphenated "date-list" / "date-text"). The regex crate has no
    // lookahead, so we require a quote or whitespace right after "date".
    let day_split = Regex::new(r#"<div class="date(?:"|\s[^"]*")>"#).unwrap();
    // Per-site accordion nested inside a day; bookable times live one level deeper.
    let loc_split = Regex::new(r#"<div class="location[\s"]"#).unwrap();
    let header_re = Regex::new(r"(?s)header-text[^>]*>(.*?)</span>").unwrap();
    let time_re = Regex::new(r"(?s)>\s*(\d{1,2}:\d{2}(?:\s*[AaPp]\.?\s*[Mm]\.?)?)\s*<").unwrap();
    let arg_re =
        Regex::new(r"(?s)selectTime\([^,]*,[^,]*,\s*(?:'([^']*)'|&quot;(.*?)&quot;)").unwrap();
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

        let loc_chunks: Vec<&str> = loc_split.split(seg).collect();
        if loc_chunks.len() > 1 {
            // multi-location: first chunk is the day header, the rest are sites.
            let mut locations = Vec::new();
            for chunk in &loc_chunks[1..] {
                let name = match header_re.captures(chunk) {
                    Some(c) => strip_tags_unescape(&c[1]),
                    None => continue,
                };
                if name.is_empty() {
                    continue;
                }
                let lfree = chunk.contains("selectTime(");
                locations.push(Location {
                    name,
                    times: extract_times(chunk, &time_re, &arg_re, &ws_re),
                    free: lfree,
                });
            }
            let free = locations.iter().any(|l| l.free);
            let times: Vec<String> = locations
                .iter()
                .filter(|l| l.free)
                .flat_map(|l| l.times.clone())
                .collect();
            days.push(Day {
                title,
                times,
                free,
                locations,
            });
        } else {
            // one-queue: times sit directly in the day block.
            let has_buttons = seg.contains("selectTime(");
            days.push(Day {
                title,
                times: extract_times(seg, &time_re, &arg_re, &ws_re),
                free: has_buttons,
                locations: vec![],
            });
        }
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
    let _ = client
        .get(target.root_url())
        .send()
        .map_err(|e| e.to_string())?;
    // 2) category / location page (part of the flow)
    let _ = client
        .get(target.index_url())
        .send()
        .map_err(|e| e.to_string())?;
    // 3) start reservation -> rendered TimeSelection
    let resp = client
        .get(target.start_url())
        .send()
        .map_err(|e| e.to_string())?;
    let resp = resp.error_for_status().map_err(|e| e.to_string())?;
    resp.text().map_err(|e| e.to_string())
}

struct CheckResult {
    ok: bool,
    total_days: usize,
    free_days: Vec<Day>,
    error: Option<String>,
}

/// Restrict a day to free locations whose name contains `needle`
/// (case-insensitive). Returns None if nothing matches.
fn apply_location_filter(day: &Day, needle: &str) -> Option<Day> {
    if day.locations.is_empty() {
        return None;
    }
    let needle = needle.to_lowercase();
    let keep: Vec<Location> = day
        .locations
        .iter()
        .filter(|l| l.free && l.name.to_lowercase().contains(&needle))
        .cloned()
        .collect();
    if keep.is_empty() {
        return None;
    }
    let times: Vec<String> = keep.iter().flat_map(|l| l.times.clone()).collect();
    Some(Day {
        title: day.title.clone(),
        times,
        free: true,
        locations: keep,
    })
}

fn check_once(target: &Target, location_filter: Option<&str>) -> CheckResult {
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
    let mut free: Vec<Day> = days.iter().filter(|d| d.free).cloned().collect();
    if let Some(needle) = location_filter {
        free = free
            .iter()
            .filter_map(|d| apply_location_filter(d, needle))
            .collect();
    }
    CheckResult {
        ok: true,
        total_days: days.len(),
        free_days: free,
        error: None,
    }
}

/// Human-readable one-line summary of a free day, including locations if present.
fn format_day(d: &Day) -> String {
    let free_locs: Vec<&Location> = d.locations.iter().filter(|l| l.free).collect();
    if !free_locs.is_empty() {
        return free_locs
            .iter()
            .map(|l| {
                let t = if l.times.is_empty() {
                    "?".to_string()
                } else {
                    l.times.join(", ")
                };
                format!("{} – {} ({})", d.title, l.name, t)
            })
            .collect::<Vec<_>>()
            .join("; ");
    }
    let t = if d.times.is_empty() {
        "?".to_string()
    } else {
        d.times.join(", ")
    };
    format!("{} ({})", d.title, t)
}

/// Stable signature over (day, location) so a new site opening re-alerts.
fn signature(free_days: &[Day]) -> Vec<String> {
    let mut parts: Vec<String> = Vec::new();
    for d in free_days {
        let free_locs: Vec<&Location> = d.locations.iter().filter(|l| l.free).collect();
        if free_locs.is_empty() {
            parts.push(d.title.clone());
        } else {
            for l in free_locs {
                parts.push(format!("{}|{}", d.title, l.name));
            }
        }
    }
    parts.sort();
    parts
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
    let summary = days.iter().map(format_day).collect::<Vec<_>>().join("; ");
    let shell = if cfg!(target_os = "windows") {
        "cmd"
    } else {
        "sh"
    };
    let flag = if cfg!(target_os = "windows") {
        "/C"
    } else {
        "-c"
    };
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
            .map(|d| {
                let locs: Vec<serde_json::Value> = d
                    .locations
                    .iter()
                    .filter(|l| l.free)
                    .map(|l| serde_json::json!({"name": l.name, "times": l.times}))
                    .collect();
                serde_json::json!({"title": d.title, "times": d.times, "locations": locs})
            })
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
        let free_locs: Vec<&Location> = d.locations.iter().filter(|l| l.free).collect();
        if free_locs.is_empty() {
            let times = if d.times.is_empty() {
                "(times available)".to_string()
            } else {
                d.times.join(", ")
            };
            println!("    ✅ {}: {}", d.title, times);
        } else {
            for l in free_locs {
                let times = if l.times.is_empty() {
                    "(times available)".to_string()
                } else {
                    l.times.join(", ")
                };
                println!("    ✅ {} – {}: {}", d.title, l.name, times);
            }
        }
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
    version,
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
    /// Only report locations whose name contains this text (case-insensitive;
    /// for tenants with a per-site accordion).
    #[arg(long, value_name = "SUBSTR")]
    location: Option<String>,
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
        let res = check_once(target, cli.location.as_deref());
        print_result(&res, cli.json, cli.quiet);
        if res.ok && !res.free_days.is_empty() {
            let sig = signature(&res.free_days);
            if Some(&sig) != last_signature.as_ref() {
                last_signature = Some(sig);
                let summary = res
                    .free_days
                    .iter()
                    .map(format_day)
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

    let res = check_once(&target, cli.location.as_deref());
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
    const MULTI_LOCATION: &str = include_str!("../../tests/fixtures/multi_location.html");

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
        assert!(
            parse_target("https://reservation.frontdesksuite.com/x/y/Home/Index?pageId=only")
                .is_err()
        );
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
        assert_eq!(free[0].times, vec!["8:30 AM", "9:00 AM", "1:15 PM"]);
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

    // --- multi-location layout (per-site accordion nested inside each day) ----

    #[test]
    fn multi_location_finds_slot_one_level_deeper() {
        let days = parse_days(MULTI_LOCATION);
        assert_eq!(days.len(), 3);
        let free: Vec<&Day> = days.iter().filter(|d| d.free).collect();
        assert_eq!(free.len(), 1);
        let d = free[0];
        assert_eq!(d.title, "Donnerstag, 11. Juni 2026");
        let free_locs: Vec<&Location> = d.locations.iter().filter(|l| l.free).collect();
        assert_eq!(free_locs.len(), 1);
        assert!(free_locs[0].name.contains("Langerfeld"));
        assert_eq!(free_locs[0].times, vec!["08:45", "09:05"]);
    }

    #[test]
    fn multi_location_full_sites_stay_booked() {
        let days = parse_days(MULTI_LOCATION);
        let thu = days
            .iter()
            .find(|d| d.title.starts_with("Donnerstag"))
            .unwrap();
        let booked: Vec<&str> = thu
            .locations
            .iter()
            .filter(|l| !l.free)
            .map(|l| l.name.as_str())
            .collect();
        assert!(booked.iter().any(|n| n.contains("Vohwinkel")));
        assert!(booked.iter().any(|n| n.contains("Ronsdorf")));
    }

    #[test]
    fn multi_location_booked_days_have_no_locations() {
        let days = parse_days(MULTI_LOCATION);
        let mon = days.iter().find(|d| d.title.starts_with("Montag")).unwrap();
        assert!(!mon.free);
        assert!(mon.locations.is_empty());
        assert!(mon.times.is_empty());
    }

    #[test]
    fn location_filter_keeps_matching_site() {
        let days = parse_days(MULTI_LOCATION);
        let thu = days
            .iter()
            .find(|d| d.title.starts_with("Donnerstag"))
            .unwrap();
        assert!(apply_location_filter(thu, "langerfeld").is_some());
        // Vohwinkel exists but is fully booked -> filtered out.
        assert!(apply_location_filter(thu, "vohwinkel").is_none());
    }
}
