// Regenerate from the worktree root, with JDK 25 and the cached Ktor 3.5.2 jars:
// CP=$(find "$HOME/.gradle/caches/modules-2/files-2.1" -name '*.jar' -print | paste -sd: -)
// java -cp "$CP" server-rs/crates/plainbase-objectstore/tests/fixtures/object-io/RedirectOracle.java > server-rs/crates/plainbase-objectstore/tests/fixtures/object-io/redirects.tsv
import io.ktor.http.URLBuilder;
import io.ktor.http.URLParserKt;
import java.nio.file.Files;
import java.nio.file.Path;

class RedirectOracle {
    public static void main(String[] args) throws Exception {
        var path = Path.of("server-rs/crates/plainbase-objectstore/tests/fixtures/object-io/redirect-input.tsv");
        for (var row : Files.readAllLines(path)) {
            var fields = row.split("\t", -1);
            var builder = new URLBuilder();
            URLParserKt.takeFrom(builder, fields[0]);
            builder.getParameters().clear();
            URLParserKt.takeFrom(builder, fields[1]);
            // Fragments are never sent in the HTTP request target.
            System.out.println(row + "\t" + builder.buildString().split("#", -1)[0]);
        }
    }
}
