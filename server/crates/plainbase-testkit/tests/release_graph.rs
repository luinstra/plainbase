use std::fs;
use std::io::ErrorKind;
use std::path::Path;
use std::process::Command;

#[test]
fn release_graph_excludes_test_mint() {
    for (scope, features) in [
        ("CLI", &[][..]),
        ("CLI --all-features", &["--all-features"][..]),
    ] {
        let mut args = vec!["--package", "plainbase-cli"];
        args.extend_from_slice(features);
        let cli = cargo_tree(&args, "normal,build");
        assert!(
            !test_mint_enabled(&cli, scope),
            "{scope} normal/build graph enables plainbase-domain/test-mint"
        );
        assert!(
            packages(&cli).all(|(_, name, _)| name != "plainbase-testkit"),
            "{scope} normal/build graph includes plainbase-testkit"
        );
    }

    let workspace = cargo_tree(&["--workspace"], "normal,build");
    assert!(
        !test_mint_enabled(&workspace, "workspace"),
        "workspace normal/build graph enables plainbase-domain/test-mint"
    );

    let with_dev = cargo_tree(&["--workspace"], "normal,build,dev");
    assert!(
        packages(&with_dev).all(|(depth, name, _)| depth == "0" || name != "plainbase-testkit"),
        "workspace graph includes a dependency on plainbase-testkit"
    );
    assert!(
        test_mint_enabled(&with_dev, "workspace with dev edges"),
        "workspace graph with dev edges must show plainbase-domain/test-mint"
    );
}

#[test]
fn no_compiler_option_grants_test_mint() {
    let server = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."));
    let required = server.join(".cargo/config.toml");
    let configs = [
        required.clone(),
        server.join(".cargo/config"),
        server.join("../.cargo/config"),
        server.join("../.cargo/config.toml"),
    ];
    let build_scripts = fs::read_dir(server.join("crates"))
        .expect("read workspace crates")
        .map(|entry| entry.expect("read workspace crate entry").path())
        .filter(|path| path.is_dir())
        .map(|path| path.join("build.rs"));
    for path in configs.into_iter().chain(build_scripts) {
        match fs::read_to_string(&path) {
            Ok(source) => assert!(
                !source.contains("test-mint"),
                "test-mint in {}",
                path.display()
            ),
            Err(error) if error.kind() == ErrorKind::NotFound && path != required => (),
            Err(error) => panic!("read {}: {error}", path.display()),
        }
    }
}

fn cargo_tree(scope: &[&str], edges: &str) -> String {
    let output = Command::new(env!("CARGO"))
        .args(["tree", "--offline", "--locked", "--target", "all"])
        .arg("--manifest-path")
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/../../Cargo.toml"))
        .arg("--color=never")
        .args(["--prefix", "depth", "--format", "\t{p}\t{f}\t"])
        .args(["--edges", edges])
        .args(scope)
        .output()
        .expect("run cargo tree");
    assert!(
        output.status.success(),
        "cargo tree {scope:?} --edges {edges} failed with {}: {}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    let tree = String::from_utf8(output.stdout).expect("cargo tree stdout is UTF-8");
    assert!(
        !tree.trim().is_empty(),
        "cargo tree {scope:?} returned no output"
    );
    tree
}

fn packages(tree: &str) -> impl Iterator<Item = (&str, &str, &str)> {
    // The trailing tab keeps Cargo's duplicate marker out of the feature list.
    tree.lines().filter_map(|line| {
        let mut fields = line.split('\t');
        let depth = fields.next()?;
        let name = fields.next()?.split_whitespace().next()?;
        let features = fields.next()?;
        Some((depth, name, features))
    })
}

fn test_mint_enabled(tree: &str, scope: &str) -> bool {
    let mut features = packages(tree)
        .filter_map(|(_, name, features)| (name == "plainbase-domain").then_some(features))
        .peekable();
    assert!(
        features.peek().is_some(),
        "plainbase-domain missing from {scope} cargo tree"
    );
    features.any(|features| features.split(',').any(|feature| feature == "test-mint"))
}
