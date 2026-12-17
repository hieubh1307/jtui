//! Snapshot tests for ADF and Jira wiki markup rendering at 60/100/140 cols,
//! plus property-ish random/garbage JSON non-panic tests.

use jtui::doc::adf::parse_adf;
use jtui::doc::render::render_doc_plain;
use jtui::doc::wiki::parse_wiki;
use serde_json::{Map, Value};
use unicode_width::UnicodeWidthStr;

const CLOUD_ISSUE_JSON: &str = include_str!("fixtures/cloud/issue_detail.json");
const DC_ISSUE_JSON: &str = include_str!("fixtures/dc/issue_detail.json");

fn load_cloud_adf_description() -> Value {
    let root: Value = serde_json::from_str(CLOUD_ISSUE_JSON).expect("valid cloud issue JSON");
    root["fields"]["description"].clone()
}

fn load_dc_wiki_description() -> String {
    let root: Value = serde_json::from_str(DC_ISSUE_JSON).expect("valid dc issue JSON");
    root["fields"]["description"]
        .as_str()
        .expect("dc description string")
        .to_string()
}

fn assert_fits_width(rendered: &str, width: u16) {
    for line in rendered.lines() {
        let w = UnicodeWidthStr::width(line);
        assert!(
            w <= usize::from(width),
            "rendered line exceeded width {width} (got {w}): {line:?}"
        );
    }
}

#[test]
fn adf_fixture_renders_at_60_100_140_cols() {
    let doc = parse_adf(&load_cloud_adf_description());

    for width in [60_u16, 100, 140] {
        let rendered = render_doc_plain(&doc, width);
        assert_fits_width(&rendered, width);
        assert!(rendered.contains("[image: screenshot.png 1280x720]"));
        let unwrapped = rendered.replace('\n', " ");
        assert!(unwrapped.contains("[unsupported: customEmbeddedDiagram]"));
        insta::assert_snapshot!(format!("adf_doc_{width}cols"), rendered);
    }
}

#[test]
fn wiki_fixture_renders_at_60_100_140_cols() {
    let doc = parse_wiki(&load_dc_wiki_description());

    for width in [60_u16, 100, 140] {
        let rendered = render_doc_plain(&doc, width);
        assert_fits_width(&rendered, width);
        assert!(rendered.contains("[image: queue-timeline.png 1024x512]"));
        assert!(rendered.contains("[unsupported: chart]"));
        insta::assert_snapshot!(format!("wiki_doc_{width}cols"), rendered);
    }
}

/// Deterministic xorshift64 PRNG for zero-dependency property-ish JSON fuzzing.
struct Rng(u64);

impl Rng {
    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn range(&mut self, bound: usize) -> usize {
        (self.next_u64() as usize) % bound.max(1)
    }
}

fn gen_garbage_json(rng: &mut Rng, depth: usize) -> Value {
    const NODE_TYPES: &[&str] = &[
        "doc",
        "paragraph",
        "heading",
        "bulletList",
        "orderedList",
        "listItem",
        "taskList",
        "taskItem",
        "codeBlock",
        "blockquote",
        "panel",
        "expand",
        "table",
        "tableRow",
        "tableHeader",
        "tableCell",
        "rule",
        "mediaSingle",
        "mediaGroup",
        "media",
        "mediaInline",
        "text",
        "mention",
        "emoji",
        "status",
        "date",
        "hardBreak",
        "inlineCard",
        "unknownNodeXYZ",
        "",
    ];
    const SAMPLE_STRINGS: &[&str] = &[
        "",
        "hello world",
        "Tiếng Việt có dấu ăâđêôơư 🚀🎉",
        "https://docs.example.internal/a/b/c/d/e/f/g/h/i/j",
        "@alice",
        "1734393600000",
        "not-a-number",
        "-999999999999999",
        "strong",
        "link",
        "warning",
    ];

    if depth >= 6 {
        return match rng.range(4) {
            0 => Value::Null,
            1 => Value::Bool(rng.range(2) == 1),
            2 => Value::Number((rng.next_u64() % 10_000).into()),
            _ => Value::String(SAMPLE_STRINGS[rng.range(SAMPLE_STRINGS.len())].to_string()),
        };
    }

    match rng.range(7) {
        0 => Value::Null,
        1 => Value::Bool(rng.range(2) == 1),
        2 => Value::Number((rng.next_u64() % 1_000_000).into()),
        3 => Value::String(SAMPLE_STRINGS[rng.range(SAMPLE_STRINGS.len())].to_string()),
        4 => {
            let len = rng.range(5);
            let arr = (0..len).map(|_| gen_garbage_json(rng, depth + 1)).collect();
            Value::Array(arr)
        }
        _ => {
            let mut obj = Map::new();
            if rng.range(5) != 0 {
                let ty = NODE_TYPES[rng.range(NODE_TYPES.len())];
                obj.insert("type".to_string(), Value::String(ty.to_string()));
            } else {
                // Intentionally wrong type for `type` field.
                obj.insert("type".to_string(), Value::Number(42.into()));
            }
            if rng.range(2) == 0 {
                obj.insert("text".to_string(), gen_garbage_json(rng, depth + 2));
            }
            if rng.range(2) == 0 {
                let mut attrs = Map::new();
                for k in [
                    "level",
                    "order",
                    "language",
                    "panelType",
                    "alt",
                    "width",
                    "height",
                    "id",
                    "text",
                    "href",
                    "color",
                    "timestamp",
                    "state",
                    "url",
                ] {
                    if rng.range(4) == 0 {
                        attrs.insert(k.to_string(), gen_garbage_json(rng, depth + 2));
                    }
                }
                obj.insert("attrs".to_string(), Value::Object(attrs));
            }
            if rng.range(2) == 0 {
                obj.insert("marks".to_string(), gen_garbage_json(rng, depth + 2));
            }
            if rng.range(2) == 0 {
                let len = rng.range(4);
                let children = (0..len).map(|_| gen_garbage_json(rng, depth + 1)).collect();
                obj.insert("content".to_string(), Value::Array(children));
            } else if rng.range(5) == 0 {
                // Wrong type for `content`.
                obj.insert(
                    "content".to_string(),
                    Value::String("bad content".to_string()),
                );
            }
            Value::Object(obj)
        }
    }
}

#[test]
fn random_garbage_adf_json_never_panics_on_parse_or_render() {
    let mut rng = Rng(0x5EED_CAFE_BABE_1234);
    for _ in 0..400 {
        let json_val = gen_garbage_json(&mut rng, 0);
        let doc = parse_adf(&json_val);
        for width in [12_u16, 60, 100] {
            let rendered = render_doc_plain(&doc, width);
            let _ = rendered.len();
        }
    }
}
