# Architecture Decision Records

Short, durable records of decisions with long-lived consequences - the *why* behind choices that
aren't obvious from the code and would otherwise be re-litigated. One file per decision, numbered,
append-only (supersede rather than rewrite).

Format: Status · Date · Deciders · Context · Decision · Consequences. Keep them tight.

| # | Decision | Status |
|---|----------|--------|
| [0001](0001-frontmatter-patcher-refuses-rather-than-parses-quoted-values.md) | The frontmatter patcher refuses ambiguous YAML rather than parsing it | Accepted |
| [0002](0002-slug-collisions-are-same-role-only.md) | Same-parent slug collisions are same-role only (page-vs-page, folder-vs-folder) | Accepted |
| [0003](0003-folder-landing-pages.md) | Folders gain client-rendered landing views at their URL prefix | Accepted |
| [0004](0004-raw-jdbc-for-derived-search-db.md) | Raw JDBC for derived-state search.db and discussions.db (app DB stays SQLDelight-only) | Accepted |
| [0005](0005-two-stage-search-palette.md) | Two-stage search palette (jump-to first, full-text on demand) | Accepted |
| [0006](0006-git-via-system-binary-not-jgit.md) | Git history via the system `git` binary (not JGit), behind a hermetic executor | Accepted |
| [0007](0007-tree-node-metadata-editorial-dates-provisional-fields.md) | Tree-node metadata: editorial dates now, provisional wire fields, Git last-modified stays distinct | Accepted |
| [0008](0008-tls-terminates-at-an-external-reverse-proxy.md) | TLS terminates at an external reverse proxy (not in-process), with a fail-closed bind guard | Accepted |
| [0009](0009-hocon-config-file-not-yaml.md) | The config file is HOCON (`plainbase.conf`), not YAML, layered under env | Superseded by [0017](0017-toml-config-at-cutover.md) |
| [0010](0010-object-storage-backend.md) | Object-storage backend: an S3-compatible bucket as the content authority | Accepted |
| [0011](0011-multi-root-document-directories.md) | Multi-root document directories: composite (root, path) keys, reserved root names, per-root editability/history | Accepted, superseded in part by 0012 (page identity) and the in-place URL-grammar notes |
| [0012](0012-per-root-page-identity.md) | Per-root page identity: `(RootName, PageId)`, rooted permalinks, no cross-root contest | Accepted |
| [0013](0013-discussions-are-files-in-a-per-root-collection.md) | Discussions are Markdown files in a per-root collection, anchored by quote, never written into pages | Accepted |
| [0014](0014-custom-themes-are-css-definitions-selected-from-data-dir.md) | Custom themes are complete CSS definitions selected from DATA_DIR, over one public input contract | Accepted |
| [0015](0015-server-home-directory.md) | Server state defaults to HOME/.plainbase | Accepted |
| [0017](0017-toml-config-at-cutover.md) | TOML configuration with a one-time converter at the 0.8 cutover | Accepted |
