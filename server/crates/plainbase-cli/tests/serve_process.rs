mod rust_only {
    use std::fs::{self, File};
    use std::io;
    use std::process::{Child, Command, Stdio};
    use std::thread;
    use std::time::{Duration, Instant};

    use plainbase_cli::{report_and_exit, run_owned_server};
    use plainbase_fs::{DataDirLock, Marker};

    const DEADLINE: Duration = Duration::from_secs(20);

    struct OwnedChild(Child);

    impl Drop for OwnedChild {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    #[test]
    fn report_and_exit_prints_the_report_and_uses_the_mapped_status() -> io::Result<()> {
        const CHILD: &str = "PLAINBASE_SERVE_REPORT_CHILD";
        if std::env::var_os(CHILD).is_some() {
            report_and_exit(run_owned_server(|_, _| Err("report sentinel".into())));
        }

        let child = Command::new(std::env::current_exe()?)
            .args([
                "--exact",
                "rust_only::report_and_exit_prints_the_report_and_uses_the_mapped_status",
            ])
            .env_clear()
            .env(CHILD, "1")
            .output()?;

        assert_eq!(child.stderr, b"Construction: report sentinel\n");
        assert_eq!(child.status.code(), Some(1));
        Ok(())
    }

    #[test]
    fn real_sigterm_to_an_armed_serve_exits_143() -> io::Result<()> {
        for args in [&["serve", "--ignored"][..], &[]] {
            let fixture = tempfile::tempdir()?;
            let state = fixture.path().join("state");
            let stderr_path = fixture.path().join("stderr.log");
            let mut child = OwnedChild(
                Command::new(env!("CARGO_BIN_EXE_plainbase"))
                    .args(args)
                    .current_dir(fixture.path())
                    .env_clear()
                    .env("DATA_DIR", &state)
                    .env("CONTENT_DIR", fixture.path().join("docs"))
                    .env("PLAINBASE_HOST", "127.0.0.1")
                    .env("PLAINBASE_PORT", "0")
                    .env("PLAINBASE_AUTH_MODE", "off")
                    .env("PLAINBASE_GIT_ENABLED", "false")
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(File::create(&stderr_path)?)
                    .spawn()?,
            );

            let deadline = Instant::now() + DEADLINE;
            loop {
                let stderr = fs::read_to_string(&stderr_path)?;
                assert_eq!(child.0.try_wait()?, None, "{args:?}\n{stderr}");
                // This line is emitted after the listener binds, past the signal arm.
                if stderr.contains("Responding at http://127.0.0.1:") {
                    break;
                }
                assert!(Instant::now() < deadline, "serve did not start\n{stderr}");
                thread::sleep(Duration::from_millis(20));
            }
            assert!(
                Command::new("/bin/kill")
                    .args(["-TERM", &child.0.id().to_string()])
                    .status()?
                    .success()
            );

            let deadline = Instant::now() + DEADLINE;
            let status = loop {
                if let Some(status) = child.0.try_wait()? {
                    break status;
                }
                assert!(Instant::now() < deadline, "serve did not exit on SIGTERM");
                thread::sleep(Duration::from_millis(20));
            };
            let stderr = fs::read_to_string(stderr_path)?;
            assert_eq!(status.code(), Some(143), "{args:?}\n{stderr}");
            assert!(stderr.contains("shutdown complete in "), "{stderr}");
            DataDirLock::try_acquire(&state, Marker::DataDir)?
                .expect("serve released the state lock before exiting")
                .release()?;
        }
        Ok(())
    }
}
