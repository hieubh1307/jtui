# P1b — Create issue / sub-task
- Backends: createmeta (Cloud `/rest/api/3/issue/createmeta/{project}/issuetypes[/{id}]`, DC `/rest/api/2/issue/createmeta/{project}/issuetypes[/{id}]`), `create(fields)`.
- `n` new issue (project from config/default, pick issue type, form from createmeta, description via composer), `N` on Detail = new sub-task of current issue. Optional templates in config (`[[profiles.x.templates]]`: name, issuetype, summary prefix, description).
- After create: push Detail of the new issue.
- Tests: wiremock both backends.
