# Ledger for testkit/markdown

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| frameworks/markdown/ProductFixtureRenderTest.kt | should render the rooted asset URL when the product fixture in $source is indexed | `product_fixture_render::should_render_the_rooted_asset_url_when_the_product_fixture_in_scripts_local_product_run_mjs_is_indexed`, `product_fixture_render::should_render_the_rooted_asset_url_when_the_product_fixture_in_src_shell_product_fixture_rs_is_indexed` | Reads the single image reference from each of `desktop/scripts/local-product-run.mjs` and `desktop/src/shell/product_fixture.rs`. Each case seeds the original Markdown and SVG, rebuilds through the real `IndexHarness`, and renders the sole indexed page over the primary snapshot view. The first `src` is `/assets/docs/fixture.svg` and `data-pb-link-error` is absent. |
