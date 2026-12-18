//! Adding the subscription to an app (docs/design/web.md, "Adding the
//! subscription to an app"): on the order page, next to the subscription
//! link, one plain link per app family that opens the app with the
//! subscription filled in, and below them a folded guide per app.
//!
//! Each button and guide is shown only once it has been tried in the real
//! app: [`TRIED`] lists those, and the control server's `import_apps`
//! setting can name others (a test server) or fewer.
//!
//! The subscription link is a secret. It goes only into these links, which
//! the buyer's own device opens; no link sends it to another site.

use serde::{Deserialize, Serialize};

use crate::page::{Lang, Site, esc};
use crate::util::percent_encode;

/// An app, or app family, the order page can help add the subscription
/// to. The setting names it by its word (`"clash"`, `"sing-box"`, …).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ImportApp {
    /// Clash family (Clash Verge Rev, FlClash): button and guides.
    #[serde(rename = "clash")]
    Clash,
    /// sing-box apps (SFA, SFI, SFM): button and guide.
    #[serde(rename = "sing-box")]
    SingBox,
    /// v2rayNG (Android): button and guide.
    #[serde(rename = "v2rayng")]
    V2rayNG,
    /// Hiddify: button and guide.
    #[serde(rename = "hiddify")]
    Hiddify,
    /// Desktop v2rayN: no import link; guide only, the manual way.
    #[serde(rename = "v2rayn")]
    V2rayN,
    /// Shadowrocket: its link format is not checked; guide only.
    #[serde(rename = "shadowrocket")]
    Shadowrocket,
}

/// Every app, in the order the page shows them.
pub const ALL: [ImportApp; 6] = [
    ImportApp::Clash,
    ImportApp::SingBox,
    ImportApp::V2rayNG,
    ImportApp::Hiddify,
    ImportApp::V2rayN,
    ImportApp::Shadowrocket,
];

/// The apps whose button and guide have been tried in the real app: shown
/// when the setting is absent. None yet.
pub const TRIED: &[ImportApp] = &[];

/// `url` with `key=value` added to its query (value not encoded: a fixed
/// word of this file).
fn with_param(url: &str, key: &str, value: &str) -> String {
    let sep = if url.contains('?') { '&' } else { '?' };
    format!("{url}{sep}{key}={value}")
}

impl ImportApp {
    /// The link that opens the app with the subscription `sub` filled in,
    /// named `name`; not yet HTML-escaped. `None` for an app without one.
    /// Every value inside is percent-encoded.
    pub fn href(self, sub: &str, name: &str) -> Option<String> {
        let enc = percent_encode;
        match self {
            // Clash Verge Rev guide, "URL schemes".
            ImportApp::Clash => Some(format!(
                "clash://install-config?url={}&name={}",
                enc(&with_param(sub, "format", "clash")),
                enc(name)
            )),
            // sing-box docs, "Clients › General".
            ImportApp::SingBox => Some(format!(
                "sing-box://import-remote-profile?url={}#{}",
                enc(&with_param(sub, "format", "sing-box")),
                enc(name)
            )),
            // v2rayNG `UrlSchemeViewModel.kt`.
            ImportApp::V2rayNG => Some(format!(
                "v2rayng://install-sub?url={}",
                enc(&with_param(sub, "format", "v2rayn"))
            )),
            // hiddify.com, "URL scheme". No format: the subscription picks
            // one by the app's User-Agent. To be tried.
            ImportApp::Hiddify => Some(format!(
                "hiddify://install-sub?url={}#{}",
                enc(sub),
                enc(name)
            )),
            ImportApp::V2rayN | ImportApp::Shadowrocket => None,
        }
    }

    /// The button's text.
    fn button(self, lang: Lang) -> Option<&'static str> {
        Some(match self {
            ImportApp::Clash => lang.t("Add to Clash", "导入到 Clash"),
            ImportApp::SingBox => lang.t("Add to sing-box", "导入到 sing-box"),
            ImportApp::V2rayNG => lang.t("Add to v2rayNG", "导入到 v2rayNG"),
            ImportApp::Hiddify => lang.t("Add to Hiddify", "导入到 Hiddify"),
            ImportApp::V2rayN | ImportApp::Shadowrocket => return None,
        })
    }

    /// The guides of this app family.
    fn guides(self) -> &'static [Guide] {
        match self {
            ImportApp::Clash => &[CLASH_VERGE_REV, FLCLASH],
            ImportApp::SingBox => &[SING_BOX],
            ImportApp::V2rayNG => &[V2RAYNG],
            ImportApp::Hiddify => &[HIDDIFY],
            ImportApp::V2rayN => &[V2RAYN],
            ImportApp::Shadowrocket => &[SHADOWROCKET],
        }
    }
}

/// The apps to show: the setting's list, else [`TRIED`]; in the order of
/// [`ALL`], each once.
pub fn shown(setting: Option<&[ImportApp]>) -> Vec<ImportApp> {
    let on = setting.unwrap_or(TRIED);
    ALL.into_iter().filter(|a| on.contains(a)).collect()
}

/// Where to get an app.
enum Get {
    /// The project's own release page (never a download mirror).
    Page(&'static str),
    /// The App Store, with the developer's name: no link.
    AppStore(&'static str),
}

/// The guide of one app: (English, Chinese) texts.
struct Guide {
    app: &'static str,
    devices: (&'static str, &'static str),
    get: Get,
    /// Where the link goes by hand, after "copy the link above".
    by_hand: (&'static str, &'static str),
    /// The app can scan a QR code.
    scan: bool,
    /// For an app that takes the base64 list, which carries no rules: where
    /// its own setting is that sends mainland China direct
    /// (docs/design/control.md, "Traffic to China"). Clash and sing-box
    /// configs carry the rule themselves.
    china: Option<(&'static str, &'static str)>,
}

const CLASH_VERGE_REV: Guide = Guide {
    app: "Clash Verge Rev",
    devices: ("Windows, macOS, Linux", "Windows、macOS、Linux"),
    get: Get::Page("https://github.com/clash-verge-rev/clash-verge-rev/releases"),
    by_hand: (
        "In the app, add a profile from a URL and paste it.",
        "在应用中从 URL 添加配置，粘贴进去。",
    ),
    scan: false,
    china: None,
};

/// The project moved from github.com/chen08209/FlClash, which forwards here.
const FLCLASH: Guide = Guide {
    app: "FlClash",
    devices: (
        "Android, Windows, macOS, Linux",
        "Android、Windows、macOS、Linux",
    ),
    get: Get::Page("https://github.com/concord-net/FlClash/releases"),
    by_hand: (
        "In the app, add a profile from a URL and paste it.",
        "在应用中从 URL 添加配置，粘贴进去。",
    ),
    scan: false,
    china: None,
};

const SING_BOX: Guide = Guide {
    app: "sing-box",
    devices: (
        "Android (SFA), iPhone and iPad (SFI), Mac (SFM)",
        "Android（SFA）、iPhone 和 iPad（SFI）、Mac（SFM）",
    ),
    get: Get::Page("https://sing-box.sagernet.org/clients/"),
    by_hand: (
        "In the app, make a new remote profile and paste it as its URL.",
        "在应用中新建远程配置（Remote），把它粘贴为 URL。",
    ),
    scan: false,
    china: None,
};

const V2RAYNG: Guide = Guide {
    app: "v2rayNG",
    devices: ("Android", "Android"),
    get: Get::Page("https://github.com/2dust/v2rayNG/releases"),
    by_hand: (
        "In the app, add a subscription group with it as the URL, then update the subscription.",
        "在应用中添加订阅分组，把它粘贴为 URL，然后更新订阅。",
    ),
    scan: true,
    // v2rayNG 2.3.15: the side menu's Routing Settings, its menu's "Import
    // predefined rulesets" and the preset "China Whitelist" (zh-CN: 路由设置,
    // 导入预定义规则集, 绕过大陆 (Whitelist)), the rules geosite:cn and
    // geoip:cn to direct (res/values*/strings.xml, ui/main/MainDrawer.kt,
    // ui/routing/RoutingSettingActivity.kt, assets/custom_routing_white). A
    // new install starts with it (handler/SettingsManager.kt
    // `initRoutingRulesets`).
    china: Some((
        "Sites in mainland China should go direct: in the side menu open <strong>Routing Settings</strong>, then in its menu choose <strong>Import predefined rulesets</strong> and <strong>China Whitelist</strong>. A new install starts with it.",
        "中国大陆的网站应直连：在侧边菜单打开<strong>路由设置</strong>，在其菜单中选<strong>导入预定义规则集</strong>，再选<strong>绕过大陆 (Whitelist)</strong>。新装的应用默认就是它。",
    )),
};

const HIDDIFY: Guide = Guide {
    app: "Hiddify",
    devices: (
        "Android, iPhone, Windows, macOS, Linux",
        "Android、iPhone、Windows、macOS、Linux",
    ),
    get: Get::Page("https://github.com/hiddify/hiddify-app/releases"),
    by_hand: (
        "In the app, press + and add it from the clipboard.",
        "在应用中点 +，从剪贴板添加。",
    ),
    scan: true,
    china: None,
};

const V2RAYN: Guide = Guide {
    app: "v2rayN",
    devices: ("Windows, macOS, Linux", "Windows、macOS、Linux"),
    get: Get::Page("https://github.com/2dust/v2rayN/releases"),
    by_hand: (
        "In the app, add a subscription group with it as the URL, then update the subscription.",
        "在应用中添加订阅分组，把它粘贴为 URL，然后更新订阅。",
    ),
    scan: false,
    // v2rayN 7.25.6: the routing list in the main window's status bar
    // (tooltip "Routing", zh-Hans 路由) holds the built-in "V4-绕过大陆
    // (Whitelist)", the rules geosite:cn and geoip:cn to direct, made the
    // default on a new install (ServiceLib/Handler/ConfigHandler.cs
    // `InitBuiltinRouting`, Sample/custom_routing_white,
    // v2rayN.Desktop/Views/StatusBarView.axaml, Resx/ResUI*.resx). Its
    // name is the same in every language.
    china: Some((
        "Sites in mainland China should go direct: in the routing list at the bottom of the main window, choose <strong>V4-绕过大陆(Whitelist)</strong>. A new install starts with it.",
        "中国大陆的网站应直连：在主窗口底部的路由列表中选择<strong>V4-绕过大陆(Whitelist)</strong>。新装的应用默认就是它。",
    )),
};

const SHADOWROCKET: Guide = Guide {
    app: "Shadowrocket",
    devices: ("iPhone, iPad", "iPhone、iPad"),
    get: Get::AppStore("Shadow Launch Technology Limited"),
    by_hand: (
        "In the app, press +, choose the type Subscribe, and paste it as the URL.",
        "在应用中点 +，类型选 Subscribe，把它粘贴为 URL。",
    ),
    scan: true,
    // Not checked: Shadowrocket is closed source with no manual of its
    // own, so the setting is not named.
    china: Some((
        "Sites in mainland China should go direct: use the app's rule-based routing, with rules that send mainland China direct.",
        "中国大陆的网站应直连：请使用应用的按规则分流，并让规则把中国大陆的网站直连。",
    )),
};

impl Site<'_> {
    /// The buttons under the subscription link `sub`; empty when no shown
    /// app has one.
    pub fn import_buttons(&self, sub: &str) -> String {
        let lang = self.lang;
        let buttons: String = self
            .import_apps
            .iter()
            .filter_map(|&a| {
                let href = a.href(sub, self.name)?;
                Some(format!(
                    "<a class=\"btn btn2\" href=\"{}\">{}</a>",
                    esc(&href),
                    a.button(lang)?
                ))
            })
            .collect();
        if buttons.is_empty() {
            return String::new();
        }
        format!(
            "<div class=\"row\">{buttons}</div>\n<p class=\"mut\">{}</p>\n",
            lang.t(
                "Each button opens the app on this device with the subscription filled in. Get the app first.",
                "每个按钮会打开本机上的应用，并填好这份订阅。请先安装应用。"
            )
        )
    }

    /// The folded guides of the shown apps, under a heading; empty when no
    /// app is shown.
    pub fn import_guides(&self, sub: &str) -> String {
        if self.import_apps.is_empty() {
            return String::new();
        }
        let lang = self.lang;
        let mut b = format!(
            "<h3>{}</h3>\n",
            lang.t("How to add it to an app", "如何添加到应用")
        );
        for &a in &self.import_apps {
            let button = a.button(lang).filter(|_| a.href(sub, self.name).is_some());
            for g in a.guides() {
                b.push_str(&self.guide(g, button));
            }
        }
        b
    }

    /// One folded guide; `button` is the text of the app's button, if it
    /// has one.
    fn guide(&self, g: &Guide, button: Option<&str>) -> String {
        let lang = self.lang;
        let get = match (&g.get, lang) {
            (Get::Page(u), Lang::En) => format!(
                "Get the app from <a href=\"{}\">the project's own page</a>, not from a download site.",
                esc(u)
            ),
            (Get::Page(u), Lang::Zh) => format!(
                "从<a href=\"{}\">项目自己的页面</a>下载应用，不要用下载站。",
                esc(u)
            ),
            (Get::AppStore(dev), Lang::En) => format!(
                "Get the app from the App Store. Its developer is {}.",
                esc(dev)
            ),
            (Get::AppStore(dev), Lang::Zh) => {
                format!("从 App Store 获取应用。开发者是 {}。", esc(dev))
            }
        };
        let mut steps = vec![get];
        if let Some(t) = button {
            steps.push(match lang {
                Lang::En => format!(
                    "One click: press <strong>{t}</strong> above. If nothing happens, update the app or add the link by hand."
                ),
                Lang::Zh => format!(
                    "一键导入：点上面的<strong>{t}</strong>。如果没有反应，请更新应用，或手动添加。"
                ),
            });
        }
        steps.push(match lang {
            Lang::En => format!("By hand: copy the link above. {}", g.by_hand.0),
            Lang::Zh => format!("手动添加：复制上面的链接。{}", g.by_hand.1),
        });
        if g.scan {
            steps.push(
                lang.t(
                    "On a phone you can scan the QR code instead.",
                    "在手机上也可以扫描二维码添加。",
                )
                .to_string(),
            );
        }
        if let Some((en, zh)) = g.china {
            steps.push(lang.t(en, zh).to_string());
        }
        let items: String = steps.iter().map(|s| format!("<li>{s}</li>")).collect();
        format!(
            "<details class=\"guide\"><summary>{} · {}</summary><ol>{items}</ol></details>\n",
            esc(g.app),
            lang.t(g.devices.0, g.devices.1)
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A subscription URL with characters a query value must encode.
    const SUB: &str = "https://shop.example:8443/sub/Ab-_c~9?x=1&y=a b#f%2F";

    fn site(lang: Lang, apps: Vec<ImportApp>) -> Site<'static> {
        Site {
            lang,
            name: "夜行 & <Co>",
            chain_id: 11_155_111,
            token: "USDC",
            import_apps: apps,
        }
    }

    impl Site<'_> {
        fn import_block(&self, sub: &str) -> String {
            self.import_buttons(sub) + &self.import_guides(sub)
        }
    }

    #[test]
    fn each_link_is_exact_and_percent_encoded() {
        let name = "夜行 & <Co>";
        let n = "%E5%A4%9C%E8%A1%8C%20%26%20%3CCo%3E";
        let base = "https%3A%2F%2Fshop.example%3A8443%2Fsub%2FAb-_c~9%3Fx%3D1%26y%3Da%20b%23f%252F";
        assert_eq!(
            ImportApp::Clash.href(SUB, name).unwrap(),
            format!("clash://install-config?url={base}%26format%3Dclash&name={n}")
        );
        assert_eq!(
            ImportApp::SingBox.href(SUB, name).unwrap(),
            format!("sing-box://import-remote-profile?url={base}%26format%3Dsing-box#{n}")
        );
        assert_eq!(
            ImportApp::V2rayNG.href(SUB, name).unwrap(),
            format!("v2rayng://install-sub?url={base}%26format%3Dv2rayn")
        );
        assert_eq!(
            ImportApp::Hiddify.href(SUB, name).unwrap(),
            format!("hiddify://install-sub?url={base}#{n}")
        );
        assert_eq!(ImportApp::V2rayN.href(SUB, name), None);
        assert_eq!(ImportApp::Shadowrocket.href(SUB, name), None);
        // A subscription URL as the server makes it: no query yet.
        assert_eq!(
            ImportApp::Clash
                .href("https://s.example/sub/tok", "s.example")
                .unwrap(),
            "clash://install-config?url=https%3A%2F%2Fs.example%2Fsub%2Ftok%3Fformat%3Dclash&name=s.example"
        );
        // Decoding the value gives back the URL with its format.
        let h = ImportApp::SingBox.href(SUB, name).unwrap();
        let v = h.split_once("url=").unwrap().1.split_once('#').unwrap().0;
        assert_eq!(
            crate::util::percent_decode(v),
            format!("{SUB}&format=sing-box")
        );
    }

    #[test]
    fn nothing_shows_by_default() {
        assert!(TRIED.is_empty());
        assert!(shown(None).is_empty());
        assert!(shown(Some(&[])).is_empty());
        assert!(site(Lang::En, vec![]).import_block(SUB).is_empty());
        // Page order, each once, whatever the setting's order.
        assert_eq!(
            shown(Some(&[
                ImportApp::Hiddify,
                ImportApp::Clash,
                ImportApp::Clash
            ])),
            vec![ImportApp::Clash, ImportApp::Hiddify]
        );
    }

    #[test]
    fn the_setting_names_apps_by_their_word() {
        let v: Vec<ImportApp> = serde_json::from_str(
            r#"["clash","sing-box","v2rayng","hiddify","v2rayn","shadowrocket"]"#,
        )
        .unwrap();
        assert_eq!(v, ALL.to_vec());
        assert!(serde_json::from_str::<Vec<ImportApp>>(r#"["Clash"]"#).is_err());
        assert!(serde_json::from_str::<Vec<ImportApp>>(r#"["nekobox"]"#).is_err());
    }

    #[test]
    fn buttons_and_guides_only_for_the_apps_shown() {
        let b = site(Lang::En, shown(Some(&[ImportApp::SingBox]))).import_block(SUB);
        assert_eq!(b.matches("<a class=\"btn btn2\"").count(), 1);
        assert!(b.contains("href=\"sing-box://import-remote-profile?url="));
        assert!(b.contains("https://sing-box.sagernet.org/clients/"));
        for other in [
            "clash://",
            "v2rayng://",
            "hiddify://",
            "2dust",
            "hiddify-app",
            "FlClash",
        ] {
            assert!(!b.contains(other), "{other}");
        }
        assert_eq!(b.matches("<details").count(), 1);

        let b = site(Lang::En, ALL.to_vec()).import_block(SUB);
        assert_eq!(b.matches("<a class=\"btn btn2\"").count(), 4);
        // Clash Verge Rev, FlClash, sing-box, v2rayNG, Hiddify, v2rayN,
        // Shadowrocket.
        assert_eq!(b.matches("<details class=\"guide\">").count(), 7);
        for u in [
            "https://github.com/clash-verge-rev/clash-verge-rev/releases",
            "https://github.com/concord-net/FlClash/releases",
            "https://sing-box.sagernet.org/clients/",
            "https://github.com/2dust/v2rayNG/releases",
            "https://github.com/hiddify/hiddify-app/releases",
            "https://github.com/2dust/v2rayN/releases",
        ] {
            assert!(b.contains(&format!("href=\"{u}\"")), "{u}");
        }
        // Manual-only apps: a guide, no button, no one-click step.
        let only =
            site(Lang::En, vec![ImportApp::V2rayN, ImportApp::Shadowrocket]).import_block(SUB);
        assert!(!only.contains("class=\"btn"));
        assert!(!only.contains("One click"));
        assert!(only.contains("App Store"));
        assert_eq!(only.matches("<details").count(), 2);
    }

    #[test]
    fn links_are_escaped_for_the_attribute() {
        let b = site(Lang::En, vec![ImportApp::Clash]).import_block(SUB);
        // The & between url and name, and the name's own, are escaped.
        assert!(b.contains("%26format%3Dclash&amp;name=%E5%A4%9C"));
        assert!(!b.contains("<Co>"));
        let hrefs: Vec<&str> = b.split("href=\"").skip(1).collect();
        for h in hrefs {
            let v = h.split('"').next().unwrap();
            assert!(
                !v.contains('<') && !v.contains('>') && !v.contains('\''),
                "{v}"
            );
            assert!(!v.contains(' '), "{v}");
        }
    }

    /// The apps that take the base64 list, which carries no rules, say
    /// where their own setting is that sends mainland China direct; the
    /// others' configs carry the rule.
    #[test]
    fn base64_apps_say_how_to_send_china_direct() {
        for (app, en, zh) in [
            (
                ImportApp::V2rayN,
                "the routing list at the bottom of the main window, choose <strong>V4-绕过大陆(Whitelist)</strong>",
                "主窗口底部的路由列表中选择<strong>V4-绕过大陆(Whitelist)</strong>",
            ),
            (
                ImportApp::V2rayNG,
                "<strong>Routing Settings</strong>, then in its menu choose <strong>Import predefined rulesets</strong> and <strong>China Whitelist</strong>",
                "<strong>路由设置</strong>，在其菜单中选<strong>导入预定义规则集</strong>，再选<strong>绕过大陆 (Whitelist)</strong>",
            ),
            (
                ImportApp::Shadowrocket,
                "rule-based routing, with rules that send mainland China direct",
                "按规则分流，并让规则把中国大陆的网站直连",
            ),
        ] {
            let e = site(Lang::En, vec![app]).import_guides(SUB);
            let z = site(Lang::Zh, vec![app]).import_guides(SUB);
            assert!(
                e.contains("<li>Sites in mainland China should go direct: "),
                "{e}"
            );
            assert!(e.contains(en), "{e}");
            assert!(z.contains("<li>中国大陆的网站应直连："), "{z}");
            assert!(z.contains(zh), "{z}");
            assert!(!e.contains("应直连") && !z.contains("should go direct"));
        }
        for app in [ImportApp::Clash, ImportApp::SingBox, ImportApp::Hiddify] {
            let e = site(Lang::En, vec![app]).import_guides(SUB);
            let z = site(Lang::Zh, vec![app]).import_guides(SUB);
            assert!(
                !e.contains("mainland China") && !z.contains("中国大陆"),
                "{e}"
            );
        }
    }

    #[test]
    fn both_languages_render() {
        let en = site(Lang::En, ALL.to_vec()).import_block(SUB);
        let zh = site(Lang::Zh, ALL.to_vec()).import_block(SUB);
        assert!(en.contains("Add to Clash") && en.contains("By hand"));
        assert!(zh.contains("导入到 Clash") && zh.contains("手动添加") && zh.contains("一键导入"));
        assert!(!zh.contains("By hand") && !en.contains("手动"));
        for b in [&en, &zh] {
            assert!(!b.contains("Sulam"));
            assert!(!b.contains("src="));
            assert!(!b.contains("<link"));
            assert!(!b.contains("<script"));
        }
    }
}
