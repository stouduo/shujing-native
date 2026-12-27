"""Build a temporary instrumented copy of the current macOS app, leaving it intact."""
from pathlib import Path
import shutil
import subprocess
import tempfile

LAB = Path(__file__).resolve().parent
ROOT = LAB.parents[1]
TARGET = ROOT / "target"
NAME = "shujing-egui-probe"


def replace(path, old, new):
    source = path.read_text()
    if source.count(old) != 1:
        raise RuntimeError(f"Expected one {old!r} in {path}. Review the current app before benchmarking.")
    path.write_text(source.replace(old, new))


def build(root):
    for file in ("Cargo.toml", "Cargo.lock"):
        shutil.copyfile(ROOT / file, root / file)
    (root / "assets").symlink_to(ROOT / "assets")
    (root / "vendor").symlink_to(ROOT / "vendor")
    (root / "crates").mkdir()
    for crate in (ROOT / "crates").iterdir():
        if crate.name != "app" and (crate / "Cargo.toml").exists():
            (root / "crates" / crate.name).symlink_to(crate)
    app = root / "crates/app"
    shutil.copytree(ROOT / "crates/app", app)
    src = app / "src"
    # Distinct executable and Cargo package so neither the production binary nor its
    # manifest is overwritten. Share the release dependency cache and lock versions.
    for manifest in (app / "Cargo.toml", root / "Cargo.lock"):
        replace(manifest, 'name = "shujing-app"', f'name = "{NAME}"')
    replace(app / "Cargo.toml", "[dependencies]", '[dependencies]\nlibc = "0.2"')
    replace(root / "Cargo.lock", ' "egui_kittest",\n "futures-util",\n "image",',
            ' "egui_kittest",\n "futures-util",\n "image",\n "libc",')
    shutil.copyfile(LAB / "src/profile.rs", src / "profile.rs")
    replace(src / "main.rs", "mod app;", "mod app;\nmod profile;")
    # Keep ten tabs as in CPUI. The active tab is the union of all ten tables.
    replace(src / "app.rs", "for name in names {\n                        self.open_table(",
            """for name in names.into_iter().filter(|n| n != "orders_01") {
                        self.open_table(""")
    replace(src / "app.rs", "if let Some(first) = struct_first {",
            """self.open_table(&conn_id, "orders_all", Some("main".to_string()));
                    if let Some(first) = struct_first {""")
    replace(src / "app.rs", "let tab = TableTab::new(conn_id.to_string(), table.to_string(), database);",
            """let mut tab = TableTab::new(conn_id.to_string(), table.to_string(), database);
        if table == "orders_all" { tab.page_size = 10_000; }""")
    # Only inject the top row into the normal table widget. Validate the actual
    # rows visited by the renderer, including any additional egui layout passes.
    mark = "let builder = egui_extras::TableBuilder::new(ui)"
    replace(src / "table_view.rs", mark, """
    let target = if rows.row_count() == 10_000 {
        static READY: std::sync::Once = std::sync::Once::new();
        READY.call_once(|| {
            assert_eq!(columns.len(), 6);
            assert_eq!(rows.cell_str(0, 0), Some("10001"));
            assert_eq!(rows.cell_str(9999, 0), Some("101000"));
            eprintln!("[egui] size={:?} scale={} row_height={}",
                body_ctx.screen_rect().size(), body_ctx.pixels_per_point(), theme::row_h());
            eprintln!("[lab] tables=10 rows={} first={}", rows.row_count(), rows.cell_str(0, 0).unwrap());
        });
        let now = std::time::Duration::from_secs_f64(ui.input(|i| i.time));
        crate::profile::scheduled_row(now, body_ctx.pixels_per_point(),
            |delay| body_ctx.request_repaint_after(delay))
    } else { None };
    """ + mark)
    mark = "let builder = match reveal {"
    replace(src / "table_view.rs", mark, """
    let builder = if let Some(top) = target {
        body_ctx.request_repaint();
        builder.vertical_scroll_offset(top as f32 * theme::row_h())
    } else { builder };
    """ + mark)
    mark = "let ri = row.index();"
    replace(src / "table_view.rs", mark, mark + "\n            crate::profile::observe(ri);")
    subprocess.run(["cargo", "build", "--release", "--locked", "--offline", "-p", NAME,
                    "--target-dir", str(TARGET)], cwd=root, check=True)
    print(TARGET / "release" / NAME)


if __name__ == "__main__":
    TARGET.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir=TARGET, prefix="egui-") as folder:
        build(Path(folder))
