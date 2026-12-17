# P1a — Edit fields
- Backends: `edit_meta(key)`, `edit(key, fields)`. Reuse `ui/form.rs`.
- `e` on Detail → pick field (fuzzy over editable fields) → form → save. Shortcuts: `a` assign (`a` then `me` or user search), `p` priority, `l` labels. Palette: `assign`, `label`, `priority`, `edit <field>`.
- Tests: wiremock editmeta + PUT for both backends.
