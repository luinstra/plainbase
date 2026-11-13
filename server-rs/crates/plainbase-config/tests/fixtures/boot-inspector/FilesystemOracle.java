import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.Comparator;
import java.util.HexFormat;

// Regenerate from the repository root with JDK 25:
// java server-rs/crates/plainbase-config/tests/fixtures/boot-inspector/FilesystemOracle.java paths > server-rs/crates/plainbase-config/tests/fixtures/boot-inspector/path-errors-jvm.tsv
// java server-rs/crates/plainbase-config/tests/fixtures/boot-inspector/FilesystemOracle.java bytes > server-rs/crates/plainbase-config/tests/fixtures/boot-inspector/path-bytes-jvm.tsv
class FilesystemOracle {
    public static void main(String[] args) throws Exception {
        Path fixtures = Path.of("server-rs/crates/plainbase-config/tests/fixtures/boot-inspector");
        if (args[0].equals("bytes")) {
            for (String hex : Files.readAllLines(fixtures.resolve("path-bytes-inputs.txt"), StandardCharsets.UTF_8)) {
                System.out.println(hex + "\t" + new String(HexFormat.of().parseHex(hex), StandardCharsets.UTF_8));
            }
            return;
        }
        Path base = Files.createTempDirectory(fixtures, "oracle-").toRealPath();
        try {
            Files.writeString(base.resolve("file"), "");
            Files.createSymbolicLink(base.resolve("loop"), Path.of("loop"));
            for (String relative : Files.readAllLines(fixtures.resolve("path-error-inputs.txt"), StandardCharsets.UTF_8)) {
                try {
                    base.resolve(relative).toRealPath();
                    throw new IllegalStateException("expected an IOException for " + relative);
                } catch (IOException error) {
                    System.out.println(relative + "\t" + error.getMessage().replace(base.toString(), "@base@"));
                }
            }
        } finally {
            try (var paths = Files.walk(base)) {
                for (Path path : paths.sorted(Comparator.reverseOrder()).toList()) Files.deleteIfExists(path);
            }
        }
    }
}
