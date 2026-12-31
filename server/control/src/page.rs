//! The buyer pages' HTML (docs/design/web.md): the shop, the order page in
//! each state, the refund pages and the error pages, in English and
//! Chinese. Plain HTML and one stylesheet (`/style.css`); the only script
//! (`/copy.js`) shows the Copy buttons. Every value that is not a fixed
//! text of this file is escaped.
//!
//! G1: no page holds a buyer's address. The order number is the order
//! contract (public on chain), never the buyer's key or refund address.

use std::sync::OnceLock;

use crate::config::{BYTES_PER_GB, CHECKOUT_TTL_SECS, Plan, TRIAL_CAP_PERCENT};
use crate::import::ImportApp;
use crate::store::{NodePlaces, OrderStatus, Places};
use crate::util;

/// The stylesheet, served at `/style.css`.
pub const STYLE: &str = include_str!("site.css");
/// The Copy buttons, served at `/copy.js`.
pub const COPY_JS: &str = include_str!("copy.js");

/// Where to get the Eravon app, the same for every seller.
pub const ERAVON_APP_URL: &str = "https://galeed.xyz/eravon";
/// How to install the Eravon app.
pub const ERAVON_INSTALL_URL: &str = "https://galeed.xyz/download#eravon";

/// A short hash of the stylesheet and script, put in their addresses
/// (`/style.css?v=…`) so they can be cached for long: a new build with
/// other content gets another address. Derived from the content only.
pub fn asset_version() -> &'static str {
    static V: OnceLock<String> = OnceLock::new();
    V.get_or_init(|| {
        let mut b = STYLE.as_bytes().to_vec();
        b.extend_from_slice(COPY_JS.as_bytes());
        util::sha256_hex(&b)[..12].to_string()
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    En,
    Zh,
}

impl Lang {
    /// `?lang=en|zh` in the address, else the first of English or Chinese
    /// in `Accept-Language` by its weight, else English. No cookie.
    pub fn pick(query: Option<&str>, accept_language: &str) -> Lang {
        if let Some(l) = query.and_then(Lang::from_code) {
            return l;
        }
        let mut best: Option<(u16, Lang)> = None;
        for item in accept_language.split(',') {
            let mut parts = item.split(';');
            let tag = parts.next().unwrap_or("").trim().to_ascii_lowercase();
            let weight = parts
                .find_map(|p| p.trim().strip_prefix("q="))
                .map_or(1000, |q| {
                    // q is 0 to 1 with up to three decimals; as thousandths.
                    let (w, f) = q.split_once('.').unwrap_or((q, ""));
                    let f = format!("{f:0<3}");
                    w.parse::<u16>().unwrap_or(0) * 1000 + f[..3].parse::<u16>().unwrap_or(0)
                });
            let primary = tag.split('-').next().unwrap_or("");
            let lang = match primary {
                "zh" => Lang::Zh,
                "en" => Lang::En,
                _ => continue,
            };
            if weight > 0 && best.is_none_or(|(b, _)| weight > b) {
                best = Some((weight, lang));
            }
        }
        best.map_or(Lang::En, |(_, l)| l)
    }

    pub fn from_code(s: &str) -> Option<Lang> {
        match s {
            "en" => Some(Lang::En),
            "zh" => Some(Lang::Zh),
            _ => None,
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            Lang::En => "en",
            Lang::Zh => "zh",
        }
    }

    fn html(self) -> &'static str {
        match self {
            Lang::En => "en",
            Lang::Zh => "zh-Hans",
        }
    }

    fn other(self) -> Lang {
        match self {
            Lang::En => Lang::Zh,
            Lang::Zh => Lang::En,
        }
    }

    /// The text in this language.
    pub fn t<'a>(self, en: &'a str, zh: &'a str) -> &'a str {
        match self {
            Lang::En => en,
            Lang::Zh => zh,
        }
    }
}

/// HTML-escapes a value for text and attribute values.
pub fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&#39;"),
            c => o.push(c),
        }
    }
    o
}

/// `path` with `lang=<code>` added, not yet escaped.
pub fn with_lang(path: &str, lang: Lang) -> String {
    let sep = if path.contains('?') { '&' } else { '?' };
    format!("{path}{sep}lang={}", lang.code())
}

/// The order page of checkout `c`, escaped for an attribute.
fn order_href(c: &str, lang: Lang) -> String {
    esc(&with_lang(&format!("/order?c={c}"), lang))
}

/// Chain names as the Eravon app shows them
/// (../eravon crates/eravon-literals/src/constants.rs `ORDER_CHAINS`).
pub fn chain_name(chain_id: u64) -> Option<&'static str> {
    match chain_id {
        1 => Some("Ethereum"),
        10 => Some("OP"),
        11_155_111 => Some("Sepolia"),
        42_161 => Some("Arbitrum"),
        8453 => Some("Base"),
        _ => None,
    }
}

/// The chain as the shop names it: a test chain says so.
fn chain_label(chain_id: u64, lang: Lang) -> String {
    match (chain_name(chain_id), chain_id) {
        (Some(n), 11_155_111) => format!("{n}{}", lang.t(" (test)", "（测试网）")),
        (Some(n), _) => n.to_string(),
        (None, id) => format!("{}{id}", lang.t("chain ", "链 ")),
    }
}

/// The order number as the Eravon app shows it: `<chain> · 0x<8 hex>…<4
/// hex>` of the order contract (../eravon
/// crates/eravon-literals/src/constants.rs `order_number`).
/// What the order page says about its own address.
pub const PAGE_KEY: (&str, &str) = (
    "This page's address is a key: anyone who has it can see the subscription and refund the order. A refund pays only your own refund address. Keep it private.",
    "本页地址就是一把钥匙：任何拿到它的人都能看到订阅，也能为这笔订单退款。退款只会付到你自己的退款地址。请勿外传。",
);

pub fn order_number(chain_id: u64, instance: &str) -> String {
    let hex = instance
        .trim()
        .trim_start_matches("0x")
        .trim_start_matches("0X")
        .to_ascii_lowercase();
    let prefix = chain_name(chain_id).map_or_else(|| chain_id.to_string(), String::from);
    let tail = hex.len().checked_sub(4).and_then(|at| hex.get(at..));
    match (hex.get(..8), tail) {
        (Some(head), Some(tail)) if hex.len() > 12 => {
            format!("{prefix} \u{b7} 0x{head}\u{2026}{tail}")
        }
        _ => format!("{prefix} \u{b7} 0x{hex}"),
    }
}

/// Bytes as a plan's GB ([`BYTES_PER_GB`], as plan titles count them), at
/// most two decimals, rounded down: "60 GB", "33.33 GB".
pub fn gigabytes(bytes: u64) -> String {
    const GB: u64 = BYTES_PER_GB;
    let whole = bytes / GB;
    // The remainder is below 2^30, so × 100 cannot overflow.
    let cents = bytes % GB * 100 / GB;
    match cents {
        0 => format!("{whole} GB"),
        c if c % 10 == 0 => format!("{whole}.{} GB", c / 10),
        c => format!("{whole}.{c:02} GB"),
    }
}

/// A plan's name from its size and length, in the page's language.
fn plan_name(lang: Lang, bytes: u64, days: u32) -> String {
    match lang {
        Lang::En if days == 1 => format!("{} · 1 day", gigabytes(bytes)),
        Lang::En => format!("{} · {days} days", gigabytes(bytes)),
        Lang::Zh => format!("{} · {days} 天", gigabytes(bytes)),
    }
}

fn date(t: i64) -> String {
    util::utc_minute(t)[..10].to_string()
}

/// Time left until `secs` from now: "2 days 5 hours", "还剩 2 天 5 小时".
fn time_left(lang: Lang, secs: i64) -> String {
    let (d, h) = (secs / 86_400, secs % 86_400 / 3_600);
    match lang {
        Lang::En => {
            let unit =
                |n: i64, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
            match (d, h) {
                (0, 0) => "less than an hour".into(),
                (0, h) => unit(h, "hour", "hours"),
                (d, 0) => unit(d, "day", "days"),
                (d, h) => format!("{} {}", unit(d, "day", "days"), unit(h, "hour", "hours")),
            }
        }
        Lang::Zh => match (d, h) {
            (0, 0) => "不到 1 小时".into(),
            (0, h) => format!("{h} 小时"),
            (d, 0) => format!("{d} 天"),
            (d, h) => format!("{d} 天 {h} 小时"),
        },
    }
}

/// What every page of one request shares.
pub struct Site<'a> {
    pub lang: Lang,
    /// The service's name, or the host of its address.
    pub name: &'a str,
    pub chain_id: u64,
    /// The symbol of the token the service is paid in ("USDC", "USDT";
    /// [`crate::config::Config::token_symbol`]).
    pub token: &'a str,
    /// The apps the order page offers to add the subscription to, in page
    /// order ([`crate::import::shown`]).
    pub import_apps: Vec<ImportApp>,
}

impl Site<'_> {
    fn t<'a>(&self, en: &'a str, zh: &'a str) -> &'a str {
        self.lang.t(en, zh)
    }

    /// A whole page. `here` is this page's address without `lang`, for the
    /// language switch; `refresh` reloads a waiting page every 30 s.
    pub fn doc(&self, title: &str, here: &str, refresh: bool, body: &str) -> String {
        let other = self.lang.other();
        let v = asset_version();
        format!(
            "<!doctype html>\n<html lang=\"{lang}\"><head><meta charset=\"utf-8\">\
             <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
             <meta name=\"referrer\" content=\"no-referrer\">{refresh}\
             <title>{title}</title>\
             <link rel=\"stylesheet\" href=\"/style.css?v={v}\">\
             <script src=\"/copy.js?v={v}\" defer></script></head>\n<body>\
             <header class=\"top\"><span class=\"host\">{name}</span>\
             <a href=\"{switch}\" hreflang=\"{olang}\" lang=\"{olang}\">{oname}</a></header>\n\
             <main>\n{body}\n</main>\n<footer>{footer}</footer>\n</body></html>\n",
            lang = self.lang.html(),
            refresh = if refresh {
                "<meta http-equiv=\"refresh\" content=\"30\">"
            } else {
                ""
            },
            title = esc(title),
            name = esc(self.name),
            switch = esc(&with_lang(here, other)),
            olang = other.html(),
            oname = other.t("English", "中文"),
            footer = self.t(
                "This service runs Sulam, open-source software. The Sulam authors do not run this service.",
                "本机场使用开源软件 Sulam 搭建。Sulam 的作者不经营这个机场。"
            ),
        )
    }

    /// The order page's address is a key (docs/design/control.md):
    /// whoever has it sees the subscription and can refund the order.
    fn bookmark(&self) -> String {
        format!(
            "<p class=\"note\">{}</p>",
            self.t(
                "<strong>Bookmark this page.</strong> Its address is the only way back to this order: the shop cannot send it again.",
                "<strong>请收藏本页。</strong>它的地址是回到这笔订单的唯一途径，机场无法再发给你。"
            )
        ) + &format!(
            "<p class=\"note\">{}</p>",
            self.t(PAGE_KEY.0, PAGE_KEY.1)
        )
    }

    fn copy_button(&self, target: &str) -> String {
        format!(
            "<button type=\"button\" class=\"btn2\" data-copy=\"{target}\" data-done=\"{}\" hidden>{}</button>",
            self.t("Copied", "已复制"),
            self.t("Copy", "复制")
        )
    }

    fn hidden(&self, c: &str) -> String {
        format!(
            "<input type=\"hidden\" name=\"c\" value=\"{}\"><input type=\"hidden\" name=\"lang\" value=\"{}\">",
            esc(c),
            self.lang.code()
        )
    }

    fn back(&self, c: &str) -> String {
        format!(
            "<a href=\"{}\">{}</a>",
            order_href(c, self.lang),
            self.t("Back to the order", "返回订单")
        )
    }

    fn plan_line(&self, p: &Plan) -> String {
        format!(
            "{} — {}",
            esc(&plan_name(self.lang, p.bytes, p.days)),
            esc(&p.price)
        )
    }

    // -----------------------------------------------------------------
    // Shop
    // -----------------------------------------------------------------

    /// The shop. `places`: where the trial nodes and all nodes are, when
    /// trial nodes are marked (docs/design/control.md#trial-nodes).
    /// The shop: each plan for sale, with whether it is sold out (its
    /// order limit reached).
    pub fn shop<'p>(
        &self,
        plans: impl Iterator<Item = (&'p Plan, bool)>,
        places: Option<&NodePlaces>,
    ) -> String {
        let token = esc(self.token);
        let mut b = format!(
            "<div class=\"intro\">{}<h1>{}</h1>\n<p class=\"lead\">{}</p></div>\n<ul class=\"plans\">\n",
            include_str!("globe.svg"),
            self.t("Plans", "套餐"),
            match self.lang {
                Lang::En => format!(
                    "Proxy subscriptions (VLESS, Hysteria 2). You pay in {token} from your own wallet, through the Eravon app."
                ),
                Lang::Zh => format!(
                    "代理订阅（VLESS、Hysteria 2）。用你自己控制的钱包，通过 Eravon 应用以 {token} 付款。"
                ),
            }
        );
        for (p, sold_out) in plans {
            if sold_out {
                b.push_str(&format!(
                    "<li><span class=\"what\">{}</span><span class=\"price\">{}</span>\
                     <span class=\"sold\">{}</span></li>\n",
                    esc(&plan_name(self.lang, p.bytes, p.days)),
                    esc(&p.price),
                    self.t("Sold out", "已售罄")
                ));
                continue;
            }
            b.push_str(&format!(
                "<li><span class=\"what\">{}</span><span class=\"price\">{}</span>\
                 <form method=\"post\" action=\"/buy\"><input type=\"hidden\" name=\"plan\" value=\"{}\">\
                 <input type=\"hidden\" name=\"lang\" value=\"{}\"><button>{}</button></form></li>\n",
                esc(&plan_name(self.lang, p.bytes, p.days)),
                esc(&p.price),
                esc(&p.id),
                self.lang.code(),
                self.t("Buy", "购买")
            ));
        }
        let chain = esc(&chain_label(self.chain_id, self.lang));
        let pct = TRIAL_CAP_PERCENT;
        b.push_str(&format!(
            "</ul>\n<h2>{every}</h2>\n<dl class=\"terms\">\n{refund}{nodes}{keep}{pay}{disputes}{logs}{privacy}</dl>\n\
             <p class=\"mut\">{need} <a href=\"{app}\">{get}</a> · <a href=\"{inst}\">{how}</a></p>",
            every = self.t("Every plan", "每个套餐都包括"),
            refund = match self.lang {
                Lang::En => format!(
                    "<dt>Refund</dt><dd>A full refund within 3 days of delivery, no questions asked. During those 3 days, traffic is capped at {pct}% of the plan.</dd>\n"
                ),
                Lang::Zh => format!(
                    "<dt>退款</dt><dd>交付后 3 天内可无条件全额退款。这 3 天里流量上限为套餐的 {pct}%。</dd>\n"
                ),
            },
            nodes = places.map_or(String::new(), |p| self.trial_term(p)),
            keep = self.t(
                "<dt>Keep early</dt><dd>Confirm the order in the Eravon app to lift the cap early. This gives up the refund.</dd>\n",
                "<dt>提前保留</dt><dd>在 Eravon 应用中确认订单，可提前解除上限，但这样就放弃了退款。</dd>\n"
            ),
            pay = match self.lang {
                Lang::En => format!(
                    "<dt>Payment</dt><dd>{token} on {chain} only. It waits in the order's own escrow contract.</dd>\n"
                ),
                Lang::Zh => format!(
                    "<dt>付款</dt><dd>只收 {chain} 上的 {token}。货款存放在这笔订单自己的托管合约里。</dd>\n"
                ),
            },
            disputes = self.t(
                "<dt>Disputes</dt><dd>Decided by the judge you choose when you pay.</dd>\n",
                "<dt>争议</dt><dd>由你付款时选定的判官裁决。</dd>\n"
            ),
            logs = self.t(
                "<dt>No-logs</dt><dd>Claimed. Backed only by the operator's word and the open-source code.</dd>\n",
                "<dt>不记日志</dt><dd>自称。依据只有运营者的承诺和开源代码。</dd>\n"
            ),
            privacy = self.t(
                "<dt>Privacy</dt><dd>Payments are public on chain. Pay from a new wallet.</dd>\n",
                "<dt>隐私</dt><dd>付款在链上公开。请用一个新钱包付款。</dd>\n"
            ),
            need = self.t(
                "You need the Eravon app to pay, version 0.1.7 or newer.",
                "付款需要 Eravon 应用，版本 0.1.7 或更新。"
            ),
            app = ERAVON_APP_URL,
            get = self.t("Get the Eravon app", "获取 Eravon 应用"),
            inst = ERAVON_INSTALL_URL,
            how = self.t("How to install", "安装说明"),
        ));
        b
    }

    /// The home page while the shop is not open yet
    /// ([`crate::config::Config::not_open`]): no plan, no Buy button.
    pub fn not_open(&self) -> String {
        format!(
            "<div class=\"intro\">{}<h1>{}</h1>\n<p class=\"lead\">{}</p></div>\n",
            include_str!("globe.svg"),
            self.t("Not open yet", "尚未开张"),
            self.t(
                "This shop is not open yet. Nothing can be bought here for now. Please come back later.",
                "这个机场还没有开张，现在不能购买。请稍后再来。"
            )
        )
    }

    /// The shop's "Nodes" term: during the refund window only trial
    /// nodes, after it every node, with where they are.
    fn trial_term(&self, p: &NodePlaces) -> String {
        let (trial, all) = (self.places(&p.trial), self.places(&p.all));
        match self.lang {
            Lang::En => format!(
                "<dt>Nodes</dt><dd>During the refund window, the subscription uses trial nodes{trial}; after it, every node{all}.</dd>\n"
            ),
            Lang::Zh => format!(
                "<dt>节点</dt><dd>退款期限内，订阅只使用试用节点{trial}；期限过后使用全部节点{all}。</dd>\n"
            ),
        }
    }

    /// Where a set of nodes is, escaped, to follow "trial nodes" or "every
    /// node": ", in A and B", with nodes without a region counted, not
    /// named; empty when there is nothing to say.
    fn places(&self, p: &Places) -> String {
        let named: Vec<String> = p.regions.iter().map(|r| esc(r)).collect();
        let n = p.unnamed;
        match self.lang {
            Lang::En => {
                let other = if n == 1 { "location" } else { "locations" };
                match (named.as_slice(), n) {
                    ([], 0) => String::new(),
                    ([], n) => format!(", in {n} unnamed {other}"),
                    ([one], 0) => format!(", in {one}"),
                    ([rest @ .., last], 0) => format!(", in {} and {last}", rest.join(", ")),
                    (all, n) => format!(", in {} and {n} other {other}", all.join(", ")),
                }
            }
            Lang::Zh => {
                let list = named.join("、");
                match (list.is_empty(), n) {
                    (true, 0) => String::new(),
                    (false, 0) => format!("（位于 {list}）"),
                    (true, n) => format!("（位于 {n} 个未注明的地点）"),
                    (false, n) => format!("（位于 {list} 及另外 {n} 个地点）"),
                }
            }
        }
    }

    /// The nodes the subscription lists now, by name and region.
    fn node_list(&self, v: &OrderView) -> String {
        if v.sub_url.is_none() {
            return String::new();
        }
        let mut b = format!("<h2>{}</h2>\n", self.t("Nodes", "节点"));
        if v.nodes.is_empty() {
            b.push_str(&format!(
                "<p class=\"mut\">{}</p>\n",
                self.t(
                    "No node is up right now. Your app gets the nodes again at its next refresh.",
                    "现在没有可用的节点。应用下次更新订阅时会重新拿到节点。"
                )
            ));
            return b;
        }
        b.push_str("<ul class=\"nodes\">");
        for n in &v.nodes {
            match &n.region {
                Some(r) => b.push_str(&format!(
                    "<li>{} <span class=\"mut\">{}</span></li>",
                    esc(&n.name),
                    esc(r)
                )),
                None => b.push_str(&format!("<li>{}</li>", esc(&n.name))),
            }
        }
        b.push_str("</ul>\n");
        b
    }

    // -----------------------------------------------------------------
    // Order page
    // -----------------------------------------------------------------

    /// The order page of checkout `c` (title, body, reload every 30 s).
    /// `error` is a fixed sentence of this file, never the buyer's input.
    pub fn order(&self, c: &str, shown: &Shown, error: Option<Msg>, now: i64) -> Page {
        let err = error.map_or(String::new(), |m| {
            format!("<p class=\"err\" role=\"alert\">{}</p>\n", self.t(m.0, m.1))
        });
        let title = self.t("Order", "订单").to_string();
        let (refresh, body) = match shown {
            Shown::Unpaid { plan, pay, .. } => {
                (false, self.unpaid(c, plan.as_deref(), pay.as_deref(), &err))
            }
            Shown::Order(v) => self.order_state(c, v, &err, now),
        };
        Page {
            title,
            body,
            refresh,
        }
    }

    fn unpaid(&self, c: &str, plan: Option<&Plan>, pay: Option<&str>, err: &str) -> String {
        let mut b = format!(
            "<h1 class=\"s-wait\">{}</h1>\n{err}",
            self.t("Not paid yet", "尚未付款")
        );
        if let Some(p) = plan {
            b.push_str(&format!("<p>{}</p>\n", self.plan_line(p)));
        }
        if let Some(u) = pay {
            b.push_str(&format!(
                "<p><a class=\"btn\" href=\"{}\">{}</a></p>\n<p class=\"mut\">{}</p>\n",
                esc(u),
                self.t("Pay in the Eravon app", "在 Eravon 应用中付款"),
                self.t(
                    "After paying, Eravon brings you back here.",
                    "付款后，Eravon 会带你回到这里。"
                )
            ));
            for m in [NEEDS_ERAVON, ONE_PER_CHECKOUT] {
                b.push_str(&format!("<p class=\"mut\">{}</p>\n", self.t(m.0, m.1)));
            }
        }
        b.push_str(&self.bookmark());
        // The plan's open window plus a day; whole days, else hours (at
        // most an hour short of it).
        let ttl = plan.map_or(CHECKOUT_TTL_SECS, Plan::checkout_ttl_secs);
        let after = if ttl % 86_400 == 0 {
            (ttl / 86_400, "days", "天")
        } else {
            (ttl / 3_600, "hours", "小时")
        };
        b.push_str(&format!(
            "\n<h2>{}</h2>\n<p>{}</p>\n<form method=\"post\" action=\"/order/receipt\">{}\
             <label for=\"receipt\">{}</label><textarea id=\"receipt\" name=\"receipt\" required spellcheck=\"false\" autocomplete=\"off\"></textarea>\
             <button>{}</button></form>\n<p class=\"mut\">{}</p>",
            self.t("Paid, but not brought back here?", "已付款，但没有回到这里？"),
            self.t(
                &format!("Paste your Eravon receipt. To get it, {}", RECEIPT_WHERE.0),
                &format!("粘贴你的 Eravon 回执。获取方法：{}", RECEIPT_WHERE.1)
            ),
            self.hidden(c),
            self.t("Receipt", "回执"),
            self.t("Check receipt", "核对回执"),
            match self.lang {
                Lang::En => format!(
                    "If no payment arrives, this page is deleted after {} {}.",
                    after.0, after.1
                ),
                Lang::Zh => format!("如果一直没有付款，本页 {} {}后删除。", after.0, after.2),
            }
        ));
        b
    }

    fn order_state(&self, c: &str, v: &OrderView, err: &str, now: i64) -> (bool, String) {
        use OrderStatus as S;
        let live = matches!(v.status, S::Opened | S::Delivered | S::Unlocked);
        let h = |class: &str, en: &str, zh: &str| {
            format!("<h1 class=\"{class}\">{}</h1>\n{err}", self.t(en, zh))
        };
        let lead = |en: &str, zh: &str| format!("<p class=\"lead\">{}</p>\n", self.t(en, zh));
        let order_h2 = format!("<h2>{}</h2>\n", self.t("Order", "订单"));
        let price = v.plan.as_ref().map(|p| esc(&p.price));
        let price = price.as_deref().unwrap_or("");

        if v.suspended && live {
            let mut b = h("s-stop", "Suspended", "已停用");
            b.push_str(&lead(
                "The operator suspended this subscription. The link does not work.",
                "运营者停用了这份订阅。链接已不能使用。",
            ));
            // A suspension does not take the refund away (G5).
            if v.can_refund {
                let says = match self.lang {
                    Lang::En => format!("You can still get {price} back."),
                    Lang::Zh => format!("你仍可以拿回 {price}。"),
                };
                b.push_str(&self.refund_box(c, &says));
            }
            b.push_str(&order_h2);
            b.push_str(&self.facts(v, false, None));
            return (false, b);
        }
        match v.status {
            S::AwaitingPayment | S::Cleared => {
                let mut b = h("s-wait", "Paid. Setting up.", "已付款，正在开通");
                b.push_str(&lead(
                    "Your payment waits in this order's own escrow contract. The operator opens the order and creates your subscription. This page reloads by itself.",
                    "你的货款存放在这笔订单自己的托管合约里。运营者开启订单并创建你的订阅。本页会自动刷新。",
                ));
                let first = if v.status == S::AwaitingPayment {
                    format!(
                        "<li class=\"now\">{}</li>",
                        self.t("Payment arriving", "付款到账中")
                    )
                } else {
                    format!(
                        "<li class=\"done\">{}</li>",
                        self.t("Payment received", "已收到付款")
                    )
                };
                let second = if v.status == S::AwaitingPayment {
                    "later"
                } else {
                    "now"
                };
                b.push_str(&format!(
                    "<ol class=\"steps\">{first}<li class=\"{second}\">{}</li><li class=\"later\">{}</li></ol>\n",
                    self.t("Order being opened", "正在开启订单"),
                    self.t("Subscription link ready", "订阅链接就绪")
                ));
                b.push_str(&self.unopened_refund());
                b.push_str(&self.bookmark());
                b.push_str(&self.facts(v, false, None));
                (true, b)
            }
            S::Flagged if v.rescreen => {
                let mut b = h("s-wait", "Paid. Being checked.", "已付款，正在核查");
                b.push_str(&lead(
                    "Your payment waits in this order's own escrow contract. The payment could not be checked yet; this is tried again every few minutes, and the order opens by itself once it passes. This page reloads by itself.",
                    "你的货款存放在这笔订单自己的托管合约里。付款暂时还无法核查；每隔几分钟会自动重试，通过后订单会自动开启。本页会自动刷新。",
                ));
                b.push_str(&self.unopened_refund());
                b.push_str(&self.bookmark());
                b.push_str(&self.facts(v, false, None));
                (true, b)
            }
            S::Flagged => {
                let mut b = h(
                    "s-wait",
                    "Paid. Waiting for the operator.",
                    "已付款，等待运营者处理",
                );
                b.push_str(&lead(
                    "Your payment waits in this order's own escrow contract. The operator checks this order by hand before opening it.",
                    "你的货款存放在这笔订单自己的托管合约里。运营者会先人工核查这笔订单，再开启。",
                ));
                b.push_str(&self.unopened_refund());
                b.push_str(&self.bookmark());
                b.push_str(&self.facts(v, false, None));
                (true, b)
            }
            S::Opened | S::Delivered if v.in_dispute => {
                let mut b = h("s-wait", "Dispute open", "争议进行中");
                b.push_str(&lead(
                    "A dispute is open in the Eravon app. The judge decides. Until then the subscription keeps working under its cap.",
                    "Eravon 应用中有一项争议正在进行，由判官裁决。在此之前，订阅照常可用，仍受上限约束。",
                ));
                b.push_str(&format!("<p>{}</p>\n", self.t(
                    "Refund and Keep and unlock are not available while the dispute is open. Follow the case on this order's <strong>Dispute</strong> tab in the Eravon app.",
                    "争议期间不能退款，也不能保留并解锁。可在 Eravon 应用中这笔订单的<strong>争议</strong>页签查看进展。"
                )));
                b.push_str(&self.bookmark());
                b.push_str(&self.link_block(v, false));
                b.push_str(&self.traffic(v, Some(self.t(
                    "After the ruling, the cap follows the share of the price the operator is paid: all of it, part of it, or none (then the order is refunded).",
                    "裁决之后，上限随运营者分得的货款比例而定：全部、部分，或没有（此时订单退款）。"
                ))));
                b.push_str(&self.node_list(v));
                b.push_str(&order_h2);
                b.push_str(&self.facts(v, true, None));
                (false, b)
            }
            // The judge did not rule in time: the case closed on chain
            // without a ruling (docs/design/control.md#disputes: shown to
            // the operator, what follows is not checked yet).
            S::Opened | S::Delivered if v.eravon_state == "lapsed" => {
                let mut b = h(
                    "s-wait",
                    "Dispute ended without a ruling",
                    "争议未经裁决结束",
                );
                b.push_str(&lead(
                    "The judge did not rule in time, so the case closed without a ruling. The operator checks this order by hand.",
                    "判官没有按时裁决，案件未经裁决就结束了。运营者会人工核查这笔订单。",
                ));
                b.push_str(&format!(
                    "<p>{}</p>\n",
                    self.t(
                        "The outcome is on this order's <strong>Dispute</strong> tab in the Eravon app.",
                        "结果可在 Eravon 应用中这笔订单的<strong>争议</strong>页签查看。"
                    )
                ));
                b.push_str(&self.bookmark());
                b.push_str(&self.link_block(v, false));
                b.push_str(&self.traffic(v, None));
                b.push_str(&self.node_list(v));
                b.push_str(&order_h2);
                b.push_str(&self.facts(v, true, None));
                (false, b)
            }
            S::Opened | S::Delivered => (false, self.ready(c, v, err, now, price)),
            S::Unlocked => {
                let mut b = h("s-ok", "Active", "使用中");
                // A dispute that left the buyer part of the plan
                // (docs/design/control.md#disputes).
                if v.dispute_closed
                    && let (Some(cap), Some(p)) = (v.cap, v.plan.as_ref())
                    && cap < p.bytes
                {
                    let g = gigabytes(cap);
                    b.push_str(&match self.lang {
                        Lang::En => format!(
                            "<p class=\"note\">The dispute was settled: your plan now has {g}.</p>\n"
                        ),
                        Lang::Zh => {
                            format!("<p class=\"note\">争议已了结：你的套餐现在有 {g}。</p>\n")
                        }
                    });
                }
                // The cap lifted and with it the trial-node limit: the
                // app has the trial nodes only until it refreshes.
                if v.more_nodes {
                    b.push_str(&format!(
                        "<p class=\"note\">{}</p>\n",
                        self.t(
                            "More nodes are now available. Refresh the subscription in your app to get them.",
                            "现在有更多节点可用。请在应用中更新订阅以获取它们。"
                        )
                    ));
                }
                b.push_str(&self.link_block(v, false));
                b.push_str(&self.traffic(v, None));
                b.push_str(&self.node_list(v));
                b.push_str(&order_h2);
                // Kept early (or closed by a dispute): the date the window
                // would have ended is still ahead, so it is not shown.
                let ended = v.refund_until.map(|t| match self.lang {
                    _ if t > now => self.t("Ended", "已结束").to_string(),
                    Lang::En => format!("Ended {}", date(t)),
                    Lang::Zh => format!("已于 {} 结束", date(t)),
                });
                b.push_str(&self.facts(v, true, ended));
                b.push_str(&self.bookmark());
                (false, b)
            }
            S::RefundRequested => {
                let mut b = h("s-wait", "Refund on its way", "退款处理中");
                b.push_str(&match self.lang {
                    Lang::En => format!(
                        "<p class=\"lead\">{price} is being returned to the refund address of your Eravon order (<strong>Refund to</strong> on its <strong>Overview</strong>). The subscription link no longer works.</p>\n"
                    ),
                    Lang::Zh => format!(
                        "<p class=\"lead\">{price} 正在退回你 Eravon 订单的退款地址（订单<strong>概况</strong>中的<strong>退款到</strong>）。订阅链接已经失效。</p>\n"
                    ),
                });
                b.push_str(&format!(
                    "<p class=\"mut\">{}</p>\n",
                    self.t(
                        "The operator sends this refund. If it does not arrive, open a dispute on this order in the Eravon app.",
                        "这笔退款由运营者发出。如果没有到账，请在 Eravon 应用中对这笔订单发起争议。"
                    )
                ));
                b.push_str(&order_h2);
                b.push_str(&self.facts(v, false, None));
                (true, b)
            }
            // Refunded on chain, but the money did not reach the refund
            // address: it waits in the order contract, and the buyer takes
            // it back in the Eravon app (Take back: ../eravon v0.1.5
            // crates/app/src/house/shown/bo.rs, `buyer-sweep`).
            S::RefundOwed if v.refund_owed => {
                let mut b = h("s-wait", "Refunded: take it back", "已退款，请取回");
                b.push_str(&match self.lang {
                    Lang::En => format!(
                        "<p class=\"lead\">{price} was refunded, but could not be sent on to the refund address of your Eravon order. It waits for you in this order's escrow contract. The subscription has ended.</p>\n"
                    ),
                    Lang::Zh => format!(
                        "<p class=\"lead\">{price} 已经退款，但没能转到你 Eravon 订单的退款地址。这笔钱在这笔订单的托管合约里等你取回。订阅已结束。</p>\n"
                    ),
                });
                b.push_str(&format!("<p>{}</p>\n", self.t(
                    "Open this order in the Eravon app and use <strong>Take back</strong>. Only your refund address can receive it.",
                    "在 Eravon 应用中打开这笔订单，按<strong>取回</strong>。只有你的退款地址能收到这笔钱。"
                )));
                b.push_str(&order_h2);
                b.push_str(&self.facts(v, false, None));
                (true, b)
            }
            S::RefundOwed => {
                let mut b = h("s-wait", "Refund on chain", "退款已上链");
                b.push_str(&match self.lang {
                    Lang::En => format!(
                        "<p class=\"lead\">{price} was refunded on chain. This page checks that it reached the refund address of your Eravon order. The subscription has ended.</p>\n"
                    ),
                    Lang::Zh => format!(
                        "<p class=\"lead\">{price} 的退款已经上链。本页正在核对它是否已到你 Eravon 订单的退款地址。订阅已结束。</p>\n"
                    ),
                });
                b.push_str(&order_h2);
                b.push_str(&self.facts(v, false, None));
                (true, b)
            }
            // G1: no refund transaction here; on an explorer it leads to
            // the buyer's address.
            S::Refunded => {
                let mut b = h("s-off", "Refunded", "已退款");
                b.push_str(&match self.lang {
                    Lang::En => format!(
                        "<p class=\"lead\">{price} was returned to the refund address of your Eravon order. The subscription has ended.</p>\n"
                    ),
                    Lang::Zh => format!(
                        "<p class=\"lead\">{price} 已退回你 Eravon 订单的退款地址。订阅已结束。</p>\n"
                    ),
                });
                b.push_str(&order_h2);
                b.push_str(&self.facts(v, false, None));
                (false, b)
            }
            S::Rejected => {
                let mut b = h("s-off", "Not opened", "未开启");
                b.push_str(&lead(
                    "The operator did not open this order. Your payment is still in its escrow contract.",
                    "运营者没有开启这笔订单。你的货款仍在它的托管合约里。",
                ));
                b.push_str(&format!("<p>{}</p>\n", self.t(
                    "Once the opening window has passed, take it back in the Eravon app with <strong>Refund unopened order</strong>.",
                    "开案期限过后，在 Eravon 应用中按<strong>未开案退款</strong>取回。"
                )));
                b.push_str(&order_h2);
                b.push_str(&self.facts(v, false, None));
                (false, b)
            }
            // The judge never accepted the case: the chain still reads
            // `awaitAccept` (or a new draw, `awaitRedraw`), never the case
            // of a T1 lapse, whose judge had accepted.
            S::DeliveryLapsed
                if matches!(v.eravon_state.as_str(), "awaitAccept" | "awaitRedraw") =>
            {
                let mut b = h("s-off", "The judge did not take the case", "判官未接单");
                b.push_str(&lead(
                    "The judge did not accept this case in time, so the order could not be delivered. The link was stopped and your full payment is being returned to the refund address of your Eravon order.",
                    "判官没有按时接下这个案件，订单无法交付。链接已停用，全部货款正在退回你 Eravon 订单的退款地址。",
                ));
                b.push_str(&order_h2);
                b.push_str(&self.facts(v, false, None));
                (false, b)
            }
            S::DeliveryLapsed => {
                let mut b = h("s-off", "Not delivered in time", "未按时交付");
                b.push_str(&lead(
                    "The order was not delivered in time. The link was stopped and the escrow returns your payment.",
                    "这笔订单没有按时交付。链接已停用，托管合约会退还你的货款。",
                ));
                b.push_str(&order_h2);
                b.push_str(&self.facts(v, false, None));
                (false, b)
            }
            // Ended without ever being opened: the payment may still sit in
            // escrow (`expired` is read as soon as the opening window
            // passes), so the Rejected guidance stays unless it is known to
            // be back.
            S::Ended if v.unopened.is_some() => {
                let mut b = h("s-off", "Not opened", "未开启");
                b.push_str(&if v.unopened == Some(Unopened::Returned) {
                    lead(
                        "This order was never opened. Your payment was returned to the refund address of your Eravon order.",
                        "这笔订单从未开启。你的货款已退回你 Eravon 订单的退款地址。",
                    )
                } else {
                    lead(
                        "This order was never opened. If you have not taken your payment back yet, open the order in the Eravon app and choose <strong>Refund unopened order</strong>.",
                        "这笔订单从未开启。如果你还没有取回货款，请在 Eravon 应用中打开这笔订单，按<strong>未开案退款</strong>取回。",
                    )
                });
                b.push_str(&order_h2);
                b.push_str(&self.facts(v, false, None));
                (false, b)
            }
            S::Expired | S::Ended => {
                let mut b = h("s-off", "Ended", "已结束");
                let text = match (v.status, v.expires_at, self.lang) {
                    (S::Expired, Some(t), Lang::En) => {
                        format!("The subscription ended on {}.", date(t))
                    }
                    (S::Expired, Some(t), Lang::Zh) => format!("订阅已于 {} 到期。", date(t)),
                    (S::Expired, None, _) => {
                        self.t("The subscription has ended.", "订阅已结束。").into()
                    }
                    _ => self.t("This order has ended.", "这笔订单已结束。").into(),
                };
                b.push_str(&format!("<p class=\"lead\">{text}</p>\n"));
                b.push_str(&order_h2);
                b.push_str(&self.facts(v, false, None));
                (false, b)
            }
        }
    }

    fn unopened_refund(&self) -> String {
        format!(
            "<p class=\"mut\">{}</p>\n",
            self.t(
                "If the order is not opened in time, take your money back in the Eravon app with <strong>Refund unopened order</strong>.",
                "如果订单没有按时开启，可在 Eravon 应用中按<strong>未开案退款</strong>取回货款。"
            )
        )
    }

    /// Opened or delivered, no dispute: the link, the traffic, the refund
    /// window and the two choices.
    fn ready(&self, c: &str, v: &OrderView, err: &str, now: i64, price: &str) -> String {
        let mut b = format!(
            "<h1 class=\"s-ok\">{}</h1>\n{err}",
            self.t("Ready", "可以使用")
        );
        b.push_str(&self.bookmark());
        b.push_str(&self.link_block(v, true));
        let full = v.plan.as_ref().map(|p| gigabytes(p.bytes));
        let capped = matches!((v.cap, v.plan.as_ref()), (Some(cap), Some(p)) if cap < p.bytes);
        let note = match (&full, capped, self.lang) {
            (Some(f), true, Lang::En) => Some(format!(
                "Capped at {TRIAL_CAP_PERCENT}% of the plan until the refund window ends or you keep the plan. Then the cap is the full {f}."
            )),
            (Some(f), true, Lang::Zh) => Some(format!(
                "退款期限结束或你保留套餐之前，流量上限为套餐的 {TRIAL_CAP_PERCENT}%。之后上限为完整的 {f}。"
            )),
            _ => None,
        };
        b.push_str(&self.traffic(v, note.as_deref()));
        b.push_str(&self.node_list(v));

        b.push_str(&format!(
            "<h2>{}</h2>\n",
            self.t("Refund window", "退款期限")
        ));
        match v.refund_until {
            Some(t) if now < t => b.push_str(&match self.lang {
                Lang::En => format!(
                    "<p>Until <span class=\"num\">{} UTC</span>, <span class=\"num\">{}</span> from now.</p>\n",
                    util::utc_minute(t),
                    time_left(self.lang, t - now)
                ),
                Lang::Zh => format!(
                    "<p>截止 <span class=\"num\">{} UTC</span>，还剩 <span class=\"num\">{}</span>。</p>\n",
                    util::utc_minute(t),
                    time_left(self.lang, t - now)
                ),
            }),
            Some(t) => b.push_str(&match self.lang {
                Lang::En => format!(
                    "<p>Ended {}. The cap lifts to the full plan once the payment is released on chain.</p>\n",
                    date(t)
                ),
                Lang::Zh => format!(
                    "<p>已于 {} 结束。货款在链上放行后，上限提升到完整套餐。</p>\n",
                    date(t)
                ),
            }),
            // Opened: the link works, but delivery is not recorded yet.
            None => b.push_str(&format!(
                "<p>{}</p>\n",
                self.t(
                    "The 3 days start when the delivery is recorded on chain. Keep and unlock is offered from then on. Until then you can get a full refund.",
                    "3 天从交付记录上链时开始，保留并解锁也从那时起提供。在此之前可以全额退款。"
                )
            )),
        }
        if v.can_refund || v.can_keep {
            b.push_str("<div class=\"two\">\n");
            if v.can_refund {
                b.push_str(&self.refund_box(
                    c,
                    &match self.lang {
                        Lang::En => format!(
                            "Get {price} back. The subscription link stops working at once."
                        ),
                        Lang::Zh => format!("退回 {price}。订阅链接随即失效。"),
                    },
                ));
            }
            if v.can_keep {
                let f = full.as_deref().unwrap_or("");
                b.push_str(&format!(
                    "<div class=\"box\"><h3>{}</h3><p>{}</p><p>{}</p></div>\n",
                    self.t("Keep and unlock", "保留并解锁"),
                    match self.lang {
                        Lang::En => format!("Lift the cap to the full {f}. This gives up the refund."),
                        Lang::Zh => format!("把上限提升到完整的 {f}，同时放弃退款。"),
                    },
                    self.t(
                        "In the Eravon app, find this order in <strong>Orders</strong> by its order number and press <strong>Confirm receipt</strong>. The cap lifts once the confirmation is on chain.",
                        "在 Eravon 应用的<strong>订单</strong>中按订单号找到这笔订单，按<strong>确认收货</strong>。确认上链后上限解除。"
                    )
                ));
            }
            b.push_str("</div>\n");
            if v.can_refund
                && v.can_keep
                && let Some(t) = v.refund_until
            {
                b.push_str(&match self.lang {
                    Lang::En => format!(
                        "<p class=\"mut\">If you do neither, the window closes on {} and the cap lifts to the full plan.</p>\n",
                        date(t)
                    ),
                    Lang::Zh => format!(
                        "<p class=\"mut\">两样都不做的话，期限在 {} 结束，上限提升到完整套餐。</p>\n",
                        date(t)
                    ),
                });
            }
        }
        b.push_str(&format!("<h2>{}</h2>\n", self.t("Order", "订单")));
        b.push_str(&self.facts(v, true, None));
        b
    }

    /// The Refund button, to the page that asks once more.
    fn refund_box(&self, c: &str, says: &str) -> String {
        format!(
            "<div class=\"box\"><h3>{}</h3><p>{says}</p>\
             <form method=\"get\" action=\"/order/refund\">{}<button class=\"btn2\">{}</button></form></div>\n",
            self.t("Refund", "退款"),
            self.hidden(c),
            self.t("Refund…", "退款…")
        )
    }

    fn link_block(&self, v: &OrderView, hint: bool) -> String {
        let Some(u) = &v.sub_url else {
            return String::new();
        };
        let mut b = format!("<h2>{}</h2>\n", self.t("Subscription link", "订阅链接"));
        if hint {
            b.push_str(&format!(
                "<p>{}</p>\n",
                self.t(
                    "Add it to your proxy app (Clash, sing-box or v2rayN) as a subscription.",
                    "把它作为订阅添加到你的代理软件（Clash、sing-box 或 v2rayN）。"
                )
            ));
        }
        b.push_str(&format!(
            "<code class=\"link\" id=\"sub-link\">{}</code>\n<div class=\"row\">{}<span class=\"mut\">{}</span></div>\n",
            esc(u),
            self.copy_button("sub-link"),
            self.t(
                "Keep it private: anyone with this link can use your traffic.",
                "请勿外传：任何拿到这个链接的人都能用你的流量。"
            )
        ));
        b.push_str(&self.import_buttons(u));
        let label = self.t("QR code of the subscription link", "订阅链接的二维码");
        if let Some(svg) = crate::qr::svg(u, label) {
            b.push_str(&format!(
                "<details><summary>{}</summary>{svg}</details>\n",
                self.t("Show QR code", "显示二维码")
            ));
        }
        b.push_str(&self.import_guides(u));
        b
    }

    fn traffic(&self, v: &OrderView, note: Option<&str>) -> String {
        let (Some(cap), Some(used)) = (v.cap, v.used) else {
            return String::new();
        };
        let (u, c) = (gigabytes(used), gigabytes(cap));
        let line = match self.lang {
            Lang::En => {
                format!("<span class=\"num\">{u}</span> of <span class=\"num\">{c}</span> used")
            }
            Lang::Zh => {
                format!("已用 <span class=\"num\">{u}</span>，共 <span class=\"num\">{c}</span>")
            }
        };
        let mut b = format!(
            "<h2>{}</h2>\n<meter min=\"0\" max=\"{cap}\" value=\"{}\">{u} / {c}</meter>\n<p>{line}</p>\n",
            self.t("Traffic", "流量"),
            used.min(cap)
        );
        if let Some(n) = note {
            b.push_str(&format!("<p class=\"mut\">{}</p>\n", esc(n)));
        }
        b
    }

    /// The order's facts: plan, end, refund window, and the order number
    /// with its full address to copy.
    fn facts(&self, v: &OrderView, ends: bool, refund: Option<String>) -> String {
        let mut b = String::from("<dl>");
        if let Some(p) = &v.plan {
            b.push_str(&format!(
                "<dt>{}</dt><dd>{}</dd>",
                self.t("Plan", "套餐"),
                self.plan_line(p)
            ));
        }
        if ends && let Some(t) = v.expires_at {
            b.push_str(&format!(
                "<dt>{}</dt><dd class=\"num\">{} UTC</dd>",
                self.t("Subscription ends", "订阅到期"),
                util::utc_minute(t)
            ));
        }
        if let Some(r) = refund {
            b.push_str(&format!(
                "<dt>{}</dt><dd>{}</dd>",
                self.t("Refund window", "退款期限"),
                esc(&r)
            ));
        }
        let known = !v.instance.is_empty();
        if known {
            // The chain may wrap away from the address, the address not.
            let n = order_number(v.chain_id, &v.instance);
            let (chain, addr) = n.split_once(" \u{b7} ").unwrap_or(("", &n));
            b.push_str(&format!(
                "<dt>{}</dt><dd class=\"id\">{} \u{b7} <span>{}</span></dd>",
                self.t("Order no.", "订单号"),
                esc(chain),
                esc(addr)
            ));
        }
        b.push_str("</dl>\n");
        if known {
            b.push_str(&format!(
                "<p class=\"mut\">{}</p>\n<code class=\"link\" id=\"order-addr\">{}</code>\n<div class=\"row\">{}</div>\n",
                self.t(
                    "To find this order in the Eravon app, paste this address into the search box of <strong>Orders</strong>.",
                    "要在 Eravon 应用中找到这笔订单，把下面的地址粘贴到<strong>订单</strong>页的搜索框。"
                ),
                esc(&v.instance),
                self.copy_button("order-addr")
            ));
        }
        b
    }

    // -----------------------------------------------------------------
    // Refund, errors
    // -----------------------------------------------------------------

    /// "Refund this order?", with the refund as a POST.
    pub fn refund_confirm(&self, c: &str, price: Option<&str>) -> String {
        let price = price.map_or_else(|| self.t("the full payment", "全部货款").to_string(), esc);
        format!(
            "<h1>{}</h1>\n<p class=\"lead\">{}</p>\n<form method=\"post\" action=\"/order/refund\" class=\"row\">{}<button>{}</button>{}</form>",
            self.t("Refund this order?", "为这笔订单退款？"),
            match self.lang {
                Lang::En => format!(
                    "You get {price} back. The subscription link stops working at once. This cannot be undone."
                ),
                Lang::Zh => format!("你将拿回 {price}。订阅链接立即失效。此操作无法撤销。"),
            },
            self.hidden(c),
            self.t("Yes, refund", "确认退款"),
            self.back(c)
        )
    }

    /// The refund cannot be done here: `why` says why; `ended` is the end
    /// of the refund window when it has passed.
    pub fn refund_refused(&self, c: &str, why: Msg, ended: Option<i64>) -> String {
        let mut text = self.t(why.0, why.1).to_string();
        if let Some(t) = ended {
            text.push_str(&match self.lang {
                Lang::En => format!(" The refund window ended on {}.", date(t)),
                Lang::Zh => format!("退款期限已于 {} 结束。", date(t)),
            });
        }
        format!(
            "<h1 class=\"s-stop\">{}</h1>\n<p>{text}</p>\n<p>{}</p>",
            self.t("Cannot refund here", "这里不能退款"),
            self.back(c)
        )
    }

    /// The refund was not sent now (Eravon or the disk did not answer).
    pub fn refund_failed(&self, c: &str) -> String {
        format!(
            "<h1>{}</h1>\n<p class=\"err\" role=\"alert\">{}</p>\n<p>{}</p>",
            self.t("Refund", "退款"),
            self.t(REFUND_TRY_AGAIN.0, REFUND_TRY_AGAIN.1),
            self.back(c)
        )
    }

    /// The return from Eravon could not be accepted.
    pub fn not_confirmed(&self, c: &str, why: Msg) -> String {
        format!(
            "<h1 class=\"s-stop\">{}</h1>\n<p>{}</p>\n<p>{}</p>\n<p>{}</p>",
            self.t("Payment not confirmed yet", "付款尚未确认"),
            self.t(why.0, why.1),
            match self.lang {
                Lang::En => format!(
                    "If you paid: {} Then paste it on your order page.",
                    RECEIPT_WHERE.0
                ),
                Lang::Zh => format!("如果你已付款：{}然后把它粘贴到订单页。", RECEIPT_WHERE.1),
            },
            self.back(c)
        )
    }

    /// The return page of a payment with several orders: none is bound.
    /// `orders`: order contract addresses already checked for form
    /// (`0x` + 40 hex), shown as order numbers; never a buyer's address
    /// (G1).
    pub fn several_orders(&self, c: &str, chain_id: u64, orders: &[String]) -> String {
        let href = order_href(c, self.lang);
        let mut b = format!(
            "<h1 class=\"s-stop\">{}</h1>\n<p class=\"lead\">{}</p>\n<p>{}</p>\n<p>{}</p>\n",
            self.t("Several orders paid", "付了多个订单"),
            self.t(
                "This shop takes one order per checkout, so none of the orders you paid is bound to this order page yet.",
                "本机场每次结账只收一个订单，所以你付的订单还没有一个绑定到这个订单页。"
            ),
            match self.lang {
                Lang::En => format!(
                    "To bind one: in the Eravon app, open <strong>Orders</strong>, pick one of these orders, press <strong>Copy receipt</strong> on its <strong>Overview</strong>, and paste it on <a href=\"{href}\">your order page</a>."
                ),
                Lang::Zh => format!(
                    "要绑定其中一个：在 Eravon 应用中打开<strong>订单</strong>，选其中一个订单，在<strong>概况</strong>里按<strong>复制回执</strong>，把它粘贴到<a href=\"{href}\">你的订单页</a>。"
                ),
            },
            self.t(
                "The other orders are never opened. Once each one's opening window has passed, take it back in the Eravon app with <strong>Refund unopened order</strong>.",
                "其余订单永远不会开启。各自的开案期限过后，在 Eravon 应用中按<strong>未开案退款</strong>逐个取回。"
            ),
        );
        if !orders.is_empty() {
            b.push_str(&format!(
                "<h2>{}</h2>\n<ul>\n",
                self.t("Orders paid", "已付的订单")
            ));
            for o in orders {
                b.push_str(&format!(
                    "<li class=\"num\">{}</li>\n",
                    esc(&order_number(chain_id, o))
                ));
            }
            b.push_str("</ul>\n");
        }
        b.push_str(&format!("<p>{}</p>", self.back(c)));
        b
    }

    pub fn no_order(&self) -> String {
        format!(
            "<h1 class=\"s-off\">{}</h1>\n<p>{}</p>",
            self.t("No such order", "找不到这笔订单"),
            self.t(
                "No such order. The address may be incomplete, or the page has expired.",
                "找不到这笔订单。地址可能不完整，或页面已过期。"
            )
        )
    }
}

/// A rendered order page.
pub struct Page {
    pub title: String,
    pub body: String,
    pub refresh: bool,
}

/// A fixed sentence in English and Chinese. May hold `<strong>`; never a
/// value from a request.
pub type Msg = (&'static str, &'static str);

/// Where the Eravon app gives the receipt (../eravon docs/manual.en.md and
/// manual.zh.md §6.2: the order's Overview).
pub const RECEIPT_WHERE: Msg = (
    "in the Eravon app, open <strong>Orders</strong>, click this order, and press <strong>Copy receipt</strong> on its <strong>Overview</strong>.",
    "在 Eravon 应用中打开<strong>订单</strong>，点开这笔订单，在<strong>概况</strong>里按<strong>复制回执</strong>。",
);

/// A pasted receipt with several orders
/// (docs/design/checkout.md#several-orders-in-one-payment).
pub const SEVERAL_ORDERS_PASTED: Msg = (
    "This receipt holds several orders. This shop takes one order per checkout. In the Eravon app, open <strong>Orders</strong>, pick one of them, press <strong>Copy receipt</strong> and paste that receipt here. The other orders are never opened: once each one's opening window has passed, take it back with <strong>Refund unopened order</strong>.",
    "这张回执包含多个订单。本机场每次结账只收一个订单。请在 Eravon 应用中打开<strong>订单</strong>，选其中一个，按<strong>复制回执</strong>，把那张回执粘贴到这里。其余订单永远不会开启：各自的开案期限过后，按<strong>未开案退款</strong>逐个取回。",
);

/// What the checkout says before paying: one subscription per checkout.
pub const ONE_PER_CHECKOUT: Msg = (
    "Each checkout buys one subscription. For a second one, start a second checkout.",
    "每次结账只买一份订阅。要第二份，请再结账一次。",
);

/// What the checkout says beside the pay button: an older app cannot pay an
/// offer on Eravon's current contract.
pub const NEEDS_ERAVON: Msg = (
    "Needs Eravon 0.1.7 or newer. If yours is older, update it first.",
    "需要 Eravon 0.1.7 或更新版本。如果你的版本较旧，请先更新。",
);

pub const REFUND_TRY_AGAIN: Msg = (
    "The refund did not go through. Try again in a few minutes.",
    "退款没有成功。请几分钟后再试。",
);

/// What the order page shows of a checkout.
pub enum Shown {
    /// No paid order bound yet: the pay link and the receipt form.
    Unpaid {
        /// The checkout's plan id, as stored.
        plan_id: String,
        plan: Option<Box<Plan>>,
        pay: Option<String>,
    },
    Order(Box<OrderView>),
}

/// What the buyer sees of an order. No address of anyone (G1): the
/// instance is the order contract.
#[derive(Debug, Clone)]
pub struct OrderView {
    pub status: OrderStatus,
    pub plan: Option<Plan>,
    pub sub_url: Option<String>,
    pub cap: Option<u64>,
    pub used: Option<u64>,
    pub expires_at: Option<i64>,
    pub refund_until: Option<i64>,
    pub can_refund: bool,
    pub can_keep: bool,
    pub in_dispute: bool,
    pub dispute_closed: bool,
    pub suspended: bool,
    /// Eravon's last state word (`lapsed`: the judge did not rule in time).
    pub eravon_state: String,
    /// Set for an `Ended` order that was never opened; `None` otherwise.
    pub unopened: Option<Unopened>,
    /// A `RefundOwed` order whose refund is known to wait in the order
    /// contract (the push to the refund address failed); false while that
    /// is not read yet.
    pub refund_owed: bool,
    pub chain_id: u64,
    /// The order contract, as Eravon gave it; empty if not known.
    pub instance: String,
    /// The nodes the subscription lists now, in its order
    /// (docs/design/control.md#trial-nodes).
    pub nodes: Vec<NodeLine>,
    /// Trial nodes are marked and the payment is released: the subscription
    /// lists every node now, and the app should refresh it.
    pub more_nodes: bool,
    /// A flagged order whose payers could not be read: screened again by
    /// itself, not waiting for a hand check. The page does not say why.
    pub rescreen: bool,
}

/// An order that ended without being opened: is its payment known to be
/// back? Eravon does not report the buyer's own refund transaction, so
/// `MaybeInEscrow` means only "not known to be back".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unopened {
    MaybeInEscrow,
    Returned,
}

/// A node as the order page lists it: the name the subscription gives it,
/// and its region if the operator set one. Never its address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeLine {
    pub name: String,
    pub region: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::share_cap;

    #[test]
    fn gigabytes_count_1024_cubed_and_round_down_to_two_decimals() {
        const G: u64 = BYTES_PER_GB;
        assert_eq!(G, 1_073_741_824);
        let plan = 100 * G;
        assert_eq!(gigabytes(share_cap(plan, 6_000)), "60 GB");
        assert_eq!(gigabytes(plan / 100 * 60), "60 GB");
        // 33.34% is a byte fraction under 33.34 GB: shown as 33.33.
        assert_eq!(gigabytes(share_cap(plan, 3_334)), "33.33 GB");
        assert_eq!(gigabytes(G * 5 / 2), "2.5 GB");
        // 1.05 GB is 1127428915.2 bytes: one byte under it is still 1.04.
        assert_eq!(gigabytes(G + G / 20), "1.04 GB");
        assert_eq!(gigabytes(G + G / 20 + 1), "1.05 GB");
        assert_eq!(gigabytes(G - 1), "0.99 GB");
        assert_eq!(gigabytes(60_000_000_000), "55.87 GB", "not 10^9");
        assert_eq!(gigabytes(0), "0 GB");
    }

    #[test]
    fn language_from_the_address_then_accept_language_then_english() {
        assert_eq!(Lang::pick(Some("zh"), "en"), Lang::Zh);
        assert_eq!(Lang::pick(Some("en"), "zh-CN"), Lang::En);
        assert_eq!(Lang::pick(Some("fr"), "zh-CN,zh;q=0.9"), Lang::Zh);
        assert_eq!(Lang::pick(None, ""), Lang::En);
        assert_eq!(Lang::pick(None, "fr-FR,fr;q=0.9"), Lang::En);
        assert_eq!(Lang::pick(None, "zh-Hans-CN"), Lang::Zh);
        assert_eq!(Lang::pick(None, "fr;q=1, en;q=0.5, zh;q=0.8"), Lang::Zh);
        assert_eq!(Lang::pick(None, "en-US,en;q=0.9,zh;q=0.8"), Lang::En);
        assert_eq!(Lang::pick(None, "zh;q=0, en;q=0.1"), Lang::En);
    }

    #[test]
    fn order_number_and_chain_names_match_the_eravon_app() {
        let a = "0x1A2b3c4d5e6f7a8b9c0d1e2f3a4b5c6d7e8f9f0e";
        assert_eq!(order_number(11_155_111, a), "Sepolia · 0x1a2b3c4d…9f0e");
        assert_eq!(order_number(10, a), "OP · 0x1a2b3c4d…9f0e");
        assert_eq!(order_number(1, a), "Ethereum · 0x1a2b3c4d…9f0e");
        assert_eq!(order_number(42_161, a), "Arbitrum · 0x1a2b3c4d…9f0e");
        assert_eq!(order_number(8453, a), "Base · 0x1a2b3c4d…9f0e");
        assert_eq!(order_number(777, a), "777 · 0x1a2b3c4d…9f0e");
        assert_eq!(order_number(10, "0xabc"), "OP · 0xabc");
        assert_eq!(chain_label(11_155_111, Lang::En), "Sepolia (test)");
        assert_eq!(chain_label(11_155_111, Lang::Zh), "Sepolia（测试网）");
        assert_eq!(chain_label(777, Lang::En), "chain 777");
        assert_eq!(chain_label(777, Lang::Zh), "链 777");
    }

    #[test]
    fn time_left_reads_in_both_languages() {
        assert_eq!(
            time_left(Lang::En, 2 * 86_400 + 5 * 3_600 + 59),
            "2 days 5 hours"
        );
        assert_eq!(time_left(Lang::En, 86_400 + 3_600), "1 day 1 hour");
        assert_eq!(time_left(Lang::En, 3 * 3_600), "3 hours");
        assert_eq!(time_left(Lang::En, 59), "less than an hour");
        assert_eq!(time_left(Lang::Zh, 2 * 86_400 + 5 * 3_600), "2 天 5 小时");
        assert_eq!(time_left(Lang::Zh, 600), "不到 1 小时");
    }

    fn view(status: OrderStatus, sub_url: Option<&str>) -> OrderView {
        OrderView {
            status,
            plan: None,
            sub_url: sub_url.map(String::from),
            cap: Some(1),
            used: Some(0),
            expires_at: Some(1_797_314_584),
            refund_until: Some(1_797_314_584),
            can_refund: true,
            can_keep: true,
            in_dispute: false,
            dispute_closed: false,
            suspended: false,
            eravon_state: String::new(),
            refund_owed: false,
            unopened: None,
            chain_id: 11_155_111,
            instance: "0x1a2b3c4d5e6f7a8b9c0d1e2f3a4b5c6d7e8f9f0e".into(),
            nodes: Vec::new(),
            more_nodes: false,
            rescreen: false,
        }
    }

    /// The order page says its address is a key, in both languages, on
    /// every page that shows the order (and before payment).
    #[test]
    fn the_order_page_says_its_address_is_a_key() {
        for lang in [Lang::En, Lang::Zh] {
            let s = Site {
                lang,
                name: "shop.example",
                chain_id: 11_155_111,
                token: "USDC",
                import_apps: crate::import::shown(Some(&[])),
            };
            let said = s.t(PAGE_KEY.0, PAGE_KEY.1);
            for st in [
                OrderStatus::AwaitingPayment,
                OrderStatus::Flagged,
                OrderStatus::Delivered,
                OrderStatus::Unlocked,
            ] {
                let v = view(st, Some("https://shop.example/sub/x"));
                let b = s.order("c", &Shown::Order(Box::new(v)), None, 0).body;
                assert!(b.contains(said), "{st:?}: {b}");
            }
            let unpaid = Shown::Unpaid {
                plan_id: "p".into(),
                plan: None,
                pay: None,
            };
            assert!(s.order("c", &unpaid, None, 0).body.contains(said));
        }
        assert!(PAGE_KEY.0.contains("refund the order") && PAGE_KEY.0.contains("Keep it private"));
        assert!(PAGE_KEY.1.contains("退款") && PAGE_KEY.1.contains("请勿外传"));
    }

    #[test]
    fn import_buttons_and_guides_sit_with_the_subscription_link() {
        const SUB: &str = "https://shop.example:8443/sub/SECRETtokenSECRETtoken";
        let site = |lang, apps: &[ImportApp]| Site {
            lang,
            name: "shop.example",
            chain_id: 11_155_111,
            token: "USDC",
            import_apps: crate::import::shown(Some(apps)),
        };
        let body = |s: &Site, v: &OrderView| {
            s.order("c", &Shown::Order(Box::new(v.clone())), None, 0)
                .body
        };
        let ready = view(OrderStatus::Delivered, Some(SUB));

        // The setting empty: the page is as before.
        let none = body(&site(Lang::En, &[]), &ready);
        assert!(!none.contains("clash://") && !none.contains("<details class=\"guide\""));

        for lang in [Lang::En, Lang::Zh] {
            let s = site(lang, &[ImportApp::Clash, ImportApp::Shadowrocket]);
            let b = body(&s, &ready);
            let link = b.find("id=\"sub-link\"").unwrap();
            let button = b.find("href=\"clash://install-config?url=").unwrap();
            let qr = b.find("<details><summary>").unwrap();
            let guide = b.find("<details class=\"guide\">").unwrap();
            assert!(link < button && button < qr && qr < guide, "{lang:?}");
            // Clash Verge Rev and FlClash; Shadowrocket.
            assert_eq!(b.matches("<details class=\"guide\">").count(), 3);
            assert!(!b.contains("sing-box://") && !b.contains("hiddify-app"));
            // The token is in the link, the button and the QR code only.
            assert!(b.contains("SECRETtokenSECRETtoken"));
            assert!(!b.contains("Sulam\""));
            let doc = s.doc("Order", "/order?c=c", false, &b);
            for tag in doc.split('<').skip(1) {
                if tag.starts_with("link") || tag.contains(" src=") {
                    assert!(
                        tag.contains("href=\"/") || tag.contains("src=\"/"),
                        "loads from another site: <{tag}"
                    );
                }
            }
        }

        // Only where the link is shown today.
        let s = site(Lang::En, &crate::import::ALL);
        for v in [
            view(OrderStatus::Refunded, Some(SUB)),
            view(OrderStatus::Cleared, None),
            OrderView {
                suspended: true,
                ..view(OrderStatus::Delivered, Some(SUB))
            },
        ] {
            let b = body(&s, &v);
            assert!(
                !b.contains("clash://") && !b.contains("class=\"guide\""),
                "{:?}",
                v.status
            );
        }
        for v in [
            view(OrderStatus::Opened, Some(SUB)),
            view(OrderStatus::Unlocked, Some(SUB)),
            OrderView {
                in_dispute: true,
                ..view(OrderStatus::Delivered, Some(SUB))
            },
        ] {
            let b = body(&s, &v);
            assert_eq!(
                b.matches("<a class=\"btn btn2\"").count(),
                4,
                "{:?}",
                v.status
            );
        }
    }

    #[test]
    fn a_window_closed_early_shows_no_date() {
        let v = view(OrderStatus::Unlocked, None);
        let until = v.refund_until.unwrap();
        for (lang, early, late) in [
            (Lang::En, "<dd>Ended</dd>", "<dd>Ended 20"),
            (Lang::Zh, "<dd>已结束</dd>", "<dd>已于 20"),
        ] {
            let s = Site {
                lang,
                name: "shop.example",
                chain_id: 11_155_111,
                token: "USDC",
                import_apps: Vec::new(),
            };
            let kept = s.order_state("c", &v, "", until - 1).1;
            assert!(kept.contains(early) && !kept.contains(late), "{kept}");
            let over = s.order_state("c", &v, "", until).1;
            assert!(over.contains(late) && !over.contains(early), "{over}");
        }
    }

    #[test]
    fn values_are_escaped() {
        assert_eq!(
            esc("<a href=\"x\">'&"),
            "&lt;a href=&quot;x&quot;&gt;&#39;&amp;"
        );
        assert_eq!(with_lang("/order?c=x", Lang::Zh), "/order?c=x&lang=zh");
        assert_eq!(with_lang("/", Lang::En), "/?lang=en");
    }

    #[test]
    fn places_name_regions_and_count_the_rest() {
        let site = |lang| Site {
            lang,
            name: "s",
            chain_id: 1,
            token: "USDC",
            import_apps: Vec::new(),
        };
        let p = |r: &[&str], unnamed| Places {
            regions: r.iter().map(|s| s.to_string()).collect(),
            unnamed,
        };
        let (en, zh) = (site(Lang::En), site(Lang::Zh));
        assert_eq!(en.places(&p(&[], 0)), "");
        assert_eq!(en.places(&p(&["Tokyo"], 0)), ", in Tokyo");
        assert_eq!(
            en.places(&p(&["Osaka", "Tokyo"], 0)),
            ", in Osaka and Tokyo"
        );
        assert_eq!(en.places(&p(&["A", "B", "C"], 0)), ", in A, B and C");
        assert_eq!(
            en.places(&p(&["A", "B"], 2)),
            ", in A, B and 2 other locations"
        );
        assert_eq!(en.places(&p(&[], 1)), ", in 1 unnamed location");
        assert_eq!(en.places(&p(&["<x>"], 0)), ", in &lt;x&gt;");
        assert_eq!(zh.places(&p(&[], 0)), "");
        assert_eq!(zh.places(&p(&["A", "B"], 0)), "（位于 A、B）");
        assert_eq!(zh.places(&p(&["A"], 3)), "（位于 A 及另外 3 个地点）");
        assert_eq!(zh.places(&p(&[], 2)), "（位于 2 个未注明的地点）");
        // No trial node, no sentence: the shop is as before.
        let plans: Vec<Plan> = Vec::new();
        let none = en.shop(plans.iter().map(|p| (p, false)), None);
        assert!(!none.contains("<dt>Nodes</dt>"));
        let with = en.shop(
            plans.iter().map(|p| (p, false)),
            Some(&NodePlaces {
                trial: p(&["Tokyo"], 0),
                all: p(&["Osaka", "Tokyo"], 0),
            }),
        );
        assert!(with.contains(
            "<dt>Nodes</dt><dd>During the refund window, the subscription uses trial nodes, in Tokyo; after it, every node, in Osaka and Tokyo.</dd>"
        ));
        assert_eq!(none, with.replace(
            "<dt>Nodes</dt><dd>During the refund window, the subscription uses trial nodes, in Tokyo; after it, every node, in Osaka and Tokyo.</dd>\n",
            ""
        ));
    }
}
