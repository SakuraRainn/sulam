//! Quarterly transparency reports (docs/design/control.md, "Transparency
//! reports"; G10): total counts for each quarter and the text the operator
//! publishes.
//!
//! The server counts suspensions and reinstatements when they happen. It
//! cannot know of a complaint, a legal request, data handed over or an
//! appeal, so the operator enters those, 0 included: a report never shows a
//! 0 nobody entered. Only totals are stored: no order, wallet, date or
//! evidence.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::page::Lang;
use crate::store::Data;
use crate::util;

/// The totals of one quarter. `None`: not entered yet.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Counts {
    pub complaints: Option<u64>,
    pub legal_requests: Option<u64>,
    pub data_handed_over: Option<u64>,
    pub appeals: Option<u64>,
    pub suspensions: u64,
    pub reinstatements: u64,
}

/// What the operator enters, by its word on the command line.
pub const ENTERED: [&str; 4] = [
    "complaints",
    "legal-requests",
    "data-handed-over",
    "appeals",
];

/// Above this a count is a typing mistake.
const MAX_COUNT: u64 = 1_000_000;

impl Counts {
    fn entered(&mut self, what: &str) -> Option<&mut Option<u64>> {
        match what {
            "complaints" => Some(&mut self.complaints),
            "legal-requests" => Some(&mut self.legal_requests),
            "data-handed-over" => Some(&mut self.data_handed_over),
            "appeals" => Some(&mut self.appeals),
            _ => None,
        }
    }

    /// The counts not entered yet.
    fn missing(&self) -> Vec<&'static str> {
        let values = [
            self.complaints,
            self.legal_requests,
            self.data_handed_over,
            self.appeals,
        ];
        ENTERED
            .into_iter()
            .zip(values)
            .filter_map(|(w, v)| v.is_none().then_some(w))
            .collect()
    }

    fn json(&self) -> Value {
        json!({
            "complaints": self.complaints, "legal-requests": self.legal_requests,
            "data-handed-over": self.data_handed_over, "appeals": self.appeals,
            "suspensions": self.suspensions, "reinstatements": self.reinstatements,
        })
    }
}

/// A calendar quarter in UTC. Its text is `2027-Q1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Quarter {
    year: u16,
    n: u8,
}

impl Quarter {
    /// The quarter `t` (Unix seconds) falls in.
    pub fn at(t: i64) -> Quarter {
        let d = util::utc_minute(t);
        let month: u8 = d[5..7].parse().unwrap_or(1);
        Quarter {
            year: d[..4].parse().unwrap_or(0),
            n: (month - 1) / 3 + 1,
        }
    }

    pub fn parse(s: &str) -> Option<Quarter> {
        let (y, n) = s.split_once("-Q")?;
        let digits = |s: &str, len| s.len() == len && s.bytes().all(|b| b.is_ascii_digit());
        if !digits(y, 4) || !digits(n, 1) {
            return None;
        }
        let q = Quarter {
            year: y.parse().ok()?,
            n: n.parse().ok()?,
        };
        (1..=4).contains(&q.n).then_some(q)
    }

    fn before(self) -> Quarter {
        match self.n {
            1 => Quarter {
                year: self.year.saturating_sub(1),
                n: 4,
            },
            n => Quarter { n: n - 1, ..self },
        }
    }

    /// Its first and last day.
    fn days(self) -> (String, String) {
        let (from, to) = match self.n {
            1 => ("01-01", "03-31"),
            2 => ("04-01", "06-30"),
            3 => ("07-01", "09-30"),
            _ => ("10-01", "12-31"),
        };
        (
            format!("{}-{from}", self.name_year()),
            format!("{}-{to}", self.name_year()),
        )
    }

    fn name_year(self) -> String {
        format!("{:04}", self.year)
    }

    pub fn name(self) -> String {
        format!("{}-Q{}", self.name_year(), self.n)
    }
}

/// Counts a suspension or a reinstatement that took effect.
pub fn count_suspension(d: &mut Data, on: bool, now: i64) {
    let c = d.reports.entry(Quarter::at(now).name()).or_default();
    if on {
        c.suspensions += 1;
    } else {
        c.reinstatements += 1;
    }
}

/// The quarter asked for, or `default`; never one that has not begun.
fn quarter(asked: Option<&str>, default: Quarter, now: i64) -> Result<Quarter, Value> {
    let q = match asked {
        None => default,
        Some(s) => Quarter::parse(s).ok_or_else(|| refuse("bad_quarter"))?,
    };
    if q > Quarter::at(now) {
        return Err(refuse("quarter_not_begun"));
    }
    Ok(q)
}

fn refuse(code: &str) -> Value {
    json!({"ok": false, "error": code})
}

/// Enters one count: `n`, or one more than now without it.
pub fn enter(d: &mut Data, what: &str, n: Option<u64>, asked: Option<&str>, now: i64) -> Value {
    let q = match quarter(asked, Quarter::at(now), now) {
        Ok(q) => q,
        Err(e) => return e,
    };
    let mut c = d.reports.get(&q.name()).cloned().unwrap_or_default();
    let Some(slot) = c.entered(what) else {
        return refuse("unknown_count");
    };
    let n = n.unwrap_or_else(|| slot.unwrap_or(0).saturating_add(1));
    if n > MAX_COUNT {
        return refuse("count_too_large");
    }
    *slot = Some(n);
    let v = json!({"ok": true, "quarter": q.name(), "counts": c.json()});
    d.reports.insert(q.name(), c);
    v
}

/// The counts of a quarter (this one by default) and what is not entered.
pub fn show(d: &Data, asked: Option<&str>, now: i64) -> Value {
    let q = match quarter(asked, Quarter::at(now), now) {
        Ok(q) => q,
        Err(e) => return e,
    };
    let c = d.reports.get(&q.name()).cloned().unwrap_or_default();
    json!({
        "ok": true, "quarter": q.name(), "over": q < Quarter::at(now),
        "counts": c.json(), "not_entered": c.missing(),
        "counting_since": d.counting_since.map(day),
    })
}

/// The report's text for a quarter that is over (the last one by default).
/// The same counts always give the same bytes, so its hash can be recorded
/// and checked later: no time of writing is in it.
pub fn draft(d: &Data, service: &str, lang: Lang, asked: Option<&str>, now: i64) -> Value {
    let q = match quarter(asked, Quarter::at(now).before(), now) {
        Ok(q) => q,
        Err(e) => return e,
    };
    if q == Quarter::at(now) {
        return refuse("quarter_not_over");
    }
    // Suspensions before the server counted them are not known.
    let Some(since) = d.counting_since.filter(|s| Quarter::at(*s) <= q) else {
        return refuse("quarter_not_counted");
    };
    let c = d.reports.get(&q.name()).cloned().unwrap_or_default();
    let missing = c.missing();
    if !missing.is_empty() {
        return json!({"ok": false, "error": "counts_not_entered", "quarter": q.name(), "not_entered": missing});
    }
    let since = (Quarter::at(since) == q).then(|| day(since));
    let text = text(service, lang, q, &c, since.as_deref());
    let sha = util::sha256_hex(text.as_bytes());
    json!({"ok": true, "quarter": q.name(), "report": text, "sha256": sha})
}

fn day(t: i64) -> String {
    util::utc_minute(t)[..10].to_string()
}

fn text(service: &str, lang: Lang, q: Quarter, c: &Counts, since: Option<&str>) -> String {
    // One line, whatever the settings file holds.
    let service = service.split_whitespace().collect::<Vec<_>>().join(" ");
    let (from, to) = q.days();
    let q = q.name();
    let n = |v: Option<u64>| v.unwrap_or(0);
    let (complaints, legal, handed, appeals) = (
        n(c.complaints),
        n(c.legal_requests),
        n(c.data_handed_over),
        n(c.appeals),
    );
    let (sus, rein) = (c.suspensions, c.reinstatements);
    match lang {
        Lang::En => {
            let since = since.map_or(String::new(), |s| {
                format!("The software began counting suspensions and reinstatements on {s}. Earlier ones are not included.\n\n")
            });
            format!(
                "# Transparency report {q}\n\n\
                 Service: {service}\n\
                 Period: {from} to {to} (UTC)\n\n\
                 | What | Count |\n\
                 |---|---|\n\
                 | Abuse complaints received | {complaints} |\n\
                 | Subscriptions suspended | {sus} |\n\
                 | Legal requests received | {legal} |\n\
                 | Legal requests for which data was handed over | {handed} |\n\
                 | Appeals received | {appeals} |\n\
                 | Subscriptions reinstated | {rein} |\n\n\
                 {since}\
                 These are totals. This report names no person, wallet or order and holds no evidence.\n\n\
                 The operator states these counts. Sulam's authors have not checked them.\n"
            )
        }
        Lang::Zh => {
            let since = since.map_or(String::new(), |s| {
                format!("软件从 {s} 起统计停用和恢复的次数，此前的不包括在内。\n\n")
            });
            format!(
                "# 透明度报告 {q}\n\n\
                 服务：{service}\n\
                 期间：{from} 至 {to}（UTC）\n\n\
                 | 项目 | 数量 |\n\
                 |---|---|\n\
                 | 收到的滥用投诉 | {complaints} |\n\
                 | 停用的订阅 | {sus} |\n\
                 | 收到的法律请求 | {legal} |\n\
                 | 交出了数据的法律请求 | {handed} |\n\
                 | 收到的申诉 | {appeals} |\n\
                 | 恢复的订阅 | {rein} |\n\n\
                 {since}\
                 以上都是总数。本报告不写明任何人、钱包或订单，也不含证据。\n\n\
                 这些数字由运营者自己声明，Sulam 的作者没有核对过。\n"
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2027-01-01 00:00:00 UTC.
    const Y27: i64 = 1_798_761_600;
    const DAY: i64 = 86_400;

    fn data(since: i64) -> Data {
        Data {
            counting_since: Some(since),
            ..Data::default()
        }
    }

    fn enter_all(d: &mut Data, q: &str, now: i64) {
        for (i, w) in ENTERED.into_iter().enumerate() {
            assert_eq!(enter(d, w, Some(i as u64), Some(q), now)["ok"], true, "{w}");
        }
    }

    #[test]
    fn quarters() {
        assert_eq!(Quarter::at(Y27 - 1).name(), "2026-Q4");
        assert_eq!(Quarter::at(Y27).name(), "2027-Q1");
        assert_eq!(Quarter::at(Y27 + 89 * DAY).name(), "2027-Q1");
        assert_eq!(Quarter::at(Y27 + 90 * DAY).name(), "2027-Q2");
        assert_eq!(Quarter::at(Y27).before().name(), "2026-Q4");
        assert!(Quarter::parse("2026-Q4") < Quarter::parse("2027-Q1"));
        for q in ["2027-Q1", "2027-Q4"] {
            assert_eq!(Quarter::parse(q).unwrap().name(), q);
        }
        for bad in [
            "", "2027", "2027-Q0", "2027-Q5", "27-Q1", "2027-q1", "2027-Q1 ", "+027-Q1",
        ] {
            assert!(Quarter::parse(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn suspensions_are_counted_in_their_quarter() {
        let mut d = data(Y27 - DAY);
        count_suspension(&mut d, true, Y27 - 1);
        count_suspension(&mut d, true, Y27);
        count_suspension(&mut d, false, Y27);
        let old = show(&d, Some("2026-Q4"), Y27);
        assert_eq!(
            (&old["counts"]["suspensions"], &old["over"]),
            (&json!(1), &json!(true))
        );
        let new = show(&d, None, Y27);
        assert_eq!(new["quarter"], "2027-Q1");
        assert_eq!(new["counts"]["suspensions"], 1);
        assert_eq!(new["counts"]["reinstatements"], 1);
    }

    #[test]
    fn counts_are_entered_and_corrected() {
        let mut d = data(Y27);
        assert_eq!(show(&d, None, Y27)["not_entered"], json!(ENTERED));
        assert_eq!(
            enter(&mut d, "complaints", None, None, Y27)["counts"]["complaints"],
            1
        );
        assert_eq!(
            enter(&mut d, "complaints", None, None, Y27)["counts"]["complaints"],
            2
        );
        assert_eq!(
            enter(&mut d, "complaints", Some(0), None, Y27)["counts"]["complaints"],
            0
        );
        for (what, n, q, error) in [
            ("suspensions", Some(1), None, "unknown_count"),
            ("x", None, None, "unknown_count"),
            ("appeals", Some(MAX_COUNT + 1), None, "count_too_large"),
            ("appeals", Some(1), Some("2027-Q2"), "quarter_not_begun"),
            ("appeals", Some(1), Some("Q2"), "bad_quarter"),
        ] {
            assert_eq!(
                enter(&mut d, what, n, q, Y27)["error"],
                error,
                "{what} {q:?}"
            );
        }
        assert_eq!(d.reports["2027-Q1"].appeals, None);
    }

    #[test]
    fn a_draft_needs_a_quarter_that_is_over_counted_and_entered() {
        let mut d = data(Y27 - DAY);
        let draft = |d: &Data, q| draft(d, "S", Lang::En, q, Y27);
        assert_eq!(draft(&d, Some("2027-Q1"))["error"], "quarter_not_over");
        assert_eq!(draft(&d, Some("2026-Q3"))["error"], "quarter_not_counted");
        // An unentered count is never shown as 0.
        let v = draft(&d, None);
        assert_eq!(v["error"], "counts_not_entered");
        assert_eq!(v["not_entered"], json!(ENTERED));
        enter_all(&mut d, "2026-Q4", Y27);
        assert_eq!(draft(&d, None)["quarter"], "2026-Q4");
        d.counting_since = None;
        assert_eq!(draft(&d, None)["error"], "quarter_not_counted");
    }

    #[test]
    fn the_same_counts_give_the_same_bytes() {
        let mut d = data(Y27 - DAY);
        enter_all(&mut d, "2026-Q4", Y27);
        count_suspension(&mut d, true, Y27 - 1);
        for lang in [Lang::En, Lang::Zh] {
            let a = draft(&d, "My\nshop | x", lang, None, Y27);
            let b = draft(&d, "My\nshop | x", lang, None, Y27 + 40 * DAY);
            assert_eq!(a, b);
            let t = a["report"].as_str().unwrap();
            assert_eq!(a["sha256"], util::sha256_hex(t.as_bytes()));
            assert!(t.contains("My shop | x\n") && t.ends_with('\n'), "{t}");
            assert!(t.contains("2026-10-01") && t.contains("2026-12-31"), "{t}");
            // The partial quarter says since when.
            assert!(t.contains("2026-12-31") && t.contains("| 1 |") && t.contains("| 3 |"));
        }
        let t = draft(&d, "S", Lang::En, None, Y27)["report"].to_string();
        assert!(t.contains("began counting suspensions and reinstatements on 2026-12-31"));
        d.counting_since = Some(Y27 - 200 * DAY);
        let t = draft(&d, "S", Lang::En, None, Y27)["report"].to_string();
        assert!(!t.contains("began counting"));
    }

    /// G10: the state holds totals only.
    #[test]
    fn a_state_without_reports_still_loads() {
        let mut v = serde_json::to_value(Data::default()).unwrap();
        v.as_object_mut().unwrap().remove("reports");
        v.as_object_mut().unwrap().remove("counting_since");
        let d: Data = serde_json::from_value(v).unwrap();
        assert!(d.reports.is_empty() && d.counting_since.is_none());
    }
}
