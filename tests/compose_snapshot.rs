//! Snapshot tests for Markdown -> ADF (Cloud) and Markdown -> Jira wiki markup (Data Center)
//! composition plus live preview round-trip rendering.

use jtui::doc::compose::{markdown_to_adf, markdown_to_wiki, preview_doc};
use jtui::doc::render::render_doc_plain;
use jtui::domain::DeploymentType;

const RICH_MARKDOWN_CLOUD: &str = "\
### Staging Verification

Verified **Chrome 131** & *Safari 18* with ~~legacy fallback~~ and `min-width: 0` on Vietnamese titles (`Sửa lỗi hiển thị`).

- Checked [Table Grid Spec](https://docs.example.internal/ui/table-grid)
  - Nested bullet with @[Alice Nguyen](5b10ac8d82e05b22cc7d4ef6)
- Keep literal `@[Not Mention](id)` and email alice@example.com intact

1. Run `cargo test --all`
2. Ping @[Lan Tran](5b10ac8d82e05b22cc7d4ef7) for QA sign-off

```rust
fn truncate_label(s: &str) -> &str {
    // @[Commented](not-a-mention)
    s.trim()
}
```

> Confirmed on staging build #418.
> Ready for release review.

---

Line one  
Line two after hard break.
";

const RICH_MARKDOWN_DC: &str = "\
### Staging Verification

Verified **Chrome 131** & *Safari 18* with ~~legacy fallback~~ and `min-width: 0` on Vietnamese titles (`Sửa lỗi hiển thị`).

- Checked [Table Grid Spec](https://docs.example.internal/ui/table-grid)
  - Nested bullet with @[Alice Nguyen](alice)
- Keep literal `@[Not Mention](id)` and email alice@example.internal intact

1. Run `cargo test --all`
2. Ping @[Lan Tran](lan) for QA sign-off

```rust
fn truncate_label(s: &str) -> &str {
    // @[Commented](not-a-mention)
    s.trim()
}
```

> Confirmed on staging build #418.
> Ready for release review.

---

Line one  
Line two after hard break.
";

#[test]
fn compose_markdown_to_cloud_adf_snapshot() {
    let adf = markdown_to_adf(RICH_MARKDOWN_CLOUD);
    let pretty = serde_json::to_string_pretty(&adf).expect("valid pretty ADF JSON");
    insta::assert_snapshot!("compose_cloud_adf", pretty);
}

#[test]
fn compose_markdown_to_dc_wiki_snapshot() {
    let wiki = markdown_to_wiki(RICH_MARKDOWN_DC);
    insta::assert_snapshot!("compose_dc_wiki", wiki);
}

#[test]
fn compose_live_preview_snapshots_both_backends() {
    let cloud_preview =
        render_doc_plain(&preview_doc(RICH_MARKDOWN_CLOUD, DeploymentType::Cloud), 80);
    insta::assert_snapshot!("compose_preview_cloud_80cols", cloud_preview);

    let dc_preview = render_doc_plain(
        &preview_doc(RICH_MARKDOWN_DC, DeploymentType::DataCenter),
        80,
    );
    insta::assert_snapshot!("compose_preview_dc_80cols", dc_preview);
}
