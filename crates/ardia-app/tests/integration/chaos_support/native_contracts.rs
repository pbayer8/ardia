use ardia_ui::settings::data::extensions_of;
use serde_json::{Value, json};

const EXTENSION_LOCATIONS: [(Option<&str>, &str); 7] = [
    (Some("FROM_STORE"), "Chrome Web Store"),
    (Some("UNPACKED"), "Unpacked"),
    (Some("THIRD_PARTY"), ""),
    (Some("INSTALLED_BY_DEFAULT"), ""),
    (Some("HELIUM_COMPONENT"), ""),
    (Some("UNKNOWN"), ""),
    (None, ""),
];

#[test]
fn chromium_extension_location_and_metadata_matrix() {
    const ID: &str = "abcdefghijklmnopabcdefghijklmnop";
    for (location, declared) in EXTENSION_LOCATIONS {
        for flag in [
            None,
            Some(json!(false)),
            Some(json!(true)),
            Some(json!("true")),
            Some(Value::Null),
        ] {
            for path in [
                None,
                Some(json!("")),
                Some(json!("/extensions/fixture")),
                Some(json!(5)),
            ] {
                for listing in [
                    None,
                    Some(json!(
                        "https://chromewebstore.google.com/detail/abcdefghijklmnopabcdefghijklmnop"
                    )),
                ] {
                    let mut row = json!({"id": ID, "version": "1"});
                    if let Some(location) = location {
                        row["location"] = json!(location);
                    }
                    if let Some(flag) = &flag {
                        row["fromWebStore"] = flag.clone();
                    }
                    if let Some(path) = &path {
                        row["path"] = path.clone();
                    }
                    if let Some(listing) = &listing {
                        row["webStoreUrl"] = listing.clone();
                    }
                    let expected = match (declared, flag.as_ref().and_then(Value::as_bool)) {
                        ("Unpacked", _) => "Unpacked",
                        ("Chrome Web Store", _) | (_, Some(true)) => "Chrome Web Store",
                        _ if location.is_none()
                            && path
                                .as_ref()
                                .and_then(Value::as_str)
                                .is_some_and(|path| !path.is_empty()) =>
                        {
                            "Unpacked"
                        }
                        _ => "",
                    };
                    let info = extensions_of(&json!({"extensions": [row]}));
                    assert_eq!(info.len(), 1, "{row}");
                    let version = if expected.is_empty() {
                        "Version 1".to_owned()
                    } else {
                        format!("Version 1 · {expected}")
                    };
                    assert_eq!(info[0].version_line(), version, "{row}");
                    assert_eq!(
                        info[0].list_subtitle().contains("Developer"),
                        expected == "Unpacked",
                        "{row}"
                    );
                }
            }
        }
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn chromium_auto_pip_eligibility_matrix() {
    use std::fmt::Write as _;
    use std::process::Command;

    let patch = include_str!("../../../../../engine/patches/chromium-auto-pip-global-switch.patch");
    let mut code = String::from(
        r#"
#include <initializer_list>
#include <string_view>
struct GURL {
  std::string_view value;
  bool SchemeIsHTTPOrHTTPS() const {
    return value.starts_with("https://") || value.starts_with("http://");
  }
  bool SchemeIsFile() const { return value.starts_with("file://"); }
};
enum ContentSetting { CONTENT_SETTING_ALLOW, CONTENT_SETTING_BLOCK, CONTENT_SETTING_ASK };
enum class ContentSettingsType { AUTO_PICTURE_IN_PICTURE };
bool g_ardia_auto_picture_in_picture_off;
struct Page {
  GURL url;
  GURL GetLastCommittedURL() const { return url; }
  const Page* web_contents() const { return this; }
  bool SchemeAllowed() const;
};
struct Settings {
  ContentSetting value;
  ContentSetting GetContentSetting(GURL, GURL, ContentSettingsType) const { return value; }
};
struct AutoPictureInPictureTabHelper : Page {
  const Settings* host_content_settings_map_;
  ContentSetting GetCurrentContentSetting() const;
};
bool Page::SchemeAllowed() const {
"#,
    );
    let hunks: Vec<_> = patch.split("\n@@ ").collect();
    let scheme = hunks
        .iter()
        .find(|hunk| hunk.contains("IsEligibleForAutoPictureInPicture"))
        .unwrap();
    let setting = hunks
        .iter()
        .find(|hunk| {
            hunk.contains("ContentSetting AutoPictureInPictureTabHelper::GetCurrentContentSetting")
        })
        .unwrap();
    for line in scheme
        .lines()
        .skip_while(|line| !line.contains("const GURL url"))
    {
        if let Some(code_line) = line.strip_prefix([' ', '+']) {
            writeln!(code, "{code_line}").unwrap();
        }
    }
    code.push_str("  return true;\n}\n");
    for line in setting.lines().skip_while(|line| {
        !line.contains("ContentSetting AutoPictureInPictureTabHelper::GetCurrentContentSetting")
    }) {
        if let Some(code_line) = line.strip_prefix([' ', '+']) {
            writeln!(code, "{code_line}").unwrap();
        }
    }
    code.push_str("  return setting;\n}\n");
    code.push_str(
        r#"
int main() {
  const GURL urls[] = {
    {"https://video.example.test/"}, {"http://192.168.1.10:8080/video"},
    {"file:///video.mp4"}, {"ftp://video.example.test/"}
  };
  const bool supported[] = {true, true, true, false};
  for (int url = 0; url < 4; ++url) {
    for (auto setting : {CONTENT_SETTING_ALLOW, CONTENT_SETTING_ASK, CONTENT_SETTING_BLOCK}) {
      const Settings settings{setting};
      const AutoPictureInPictureTabHelper page{{urls[url]}, &settings};
      for (bool global_off : {false, true}) {
        g_ardia_auto_picture_in_picture_off = global_off;
        const ContentSetting actual = page.GetCurrentContentSetting();
        const auto expected = global_off ? CONTENT_SETTING_BLOCK : setting;
        if (actual != expected || page.SchemeAllowed() != supported[url]) return 1 + url;
        const bool eligible = page.SchemeAllowed() && actual != CONTENT_SETTING_BLOCK;
        if (eligible != (supported[url] && !global_off && setting != CONTENT_SETTING_BLOCK))
          return 5 + url;
      }
    }
  }
}
"#,
    );
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("auto_pip.cc");
    let program = dir.path().join("auto_pip");
    std::fs::write(&source, code).unwrap();
    let compiler = std::env::var_os("CXX").unwrap_or_else(|| "c++".into());
    let output = Command::new(compiler)
        .args(["-std=c++20", "-o"])
        .arg(&program)
        .arg(&source)
        .output()
        .expect("start C++ compiler");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let status = Command::new(program).status().expect("run Auto-PiP matrix");
    assert!(
        status.success(),
        "Auto-PiP matrix failed for URL case {status}"
    );
}
