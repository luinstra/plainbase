import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;

// Regenerate from the repository root with JDK 25:
// java server-rs/crates/plainbase-config/tests/fixtures/boot-inspector/ThemeDirectoryOracle.java > server-rs/crates/plainbase-config/tests/fixtures/boot-inspector/themes-jvm.tsv
class ThemeDirectoryOracle {
    public static void main(String[] args) throws Exception {
        Path fixtures = Path.of("server-rs/crates/plainbase-config/tests/fixtures/boot-inspector");
        Path data = Path.of("/state");
        for (String raw : Files.readAllLines(fixtures.resolve("theme-inputs.txt"), StandardCharsets.UTF_8)) {
            Path path = data.resolve(raw);
            boolean accepted = data.equals(path.getParent()) && path.getFileName().toString().equalsIgnoreCase("themes");
            System.out.println(raw + "\t" + accepted);
        }
    }
}
