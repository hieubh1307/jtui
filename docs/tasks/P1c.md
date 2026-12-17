# P1c — Upload + paste image
- Backends: `upload(key, path)` multipart, header `X-Atlassian-Token: no-check`.
- Attachments tab: `u` upload (path input with completion), progress toast.
- Composer: `Ctrl+V` with an image in the clipboard (arboard) → save PNG to temp, upload as attachment, insert image reference (ADF mediaSingle needs a media id → for Cloud insert as attachment + text reference `!name.png!`-equivalent; document the limitation if inline embedding is not possible via REST).
- Tests: wiremock multipart upload.
