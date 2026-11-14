// Regenerate from the worktree root with JDK 25 and the compiled Kotlin distribution:
// java --class-path "$ORACLE_CP" server-rs/crates/plainbase-objectstore/tests/fixtures/s3-client/AuthorizationOracle.java server-rs/crates/plainbase-objectstore/tests/fixtures/s3-client/authorization.txt server-rs/crates/plainbase-objectstore/tests/fixtures/s3-client/duplicate-headers.tsv server-rs/crates/plainbase-objectstore/tests/fixtures/s3-client/duplicate-authorization.txt
import com.plainbase.frameworks.objectstore.S3Addressing;
import com.plainbase.frameworks.objectstore.S3ClientConfig;
import com.plainbase.frameworks.objectstore.S3ObjectClient;
import io.ktor.http.HttpMethod;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.time.Instant;
import java.util.List;
import java.util.Map;
import java.util.LinkedHashMap;
import kotlin.Unit;

class AuthorizationOracle {
    public static void main(String[] args) throws Exception {
        var config = new S3ClientConfig(
            "https://s3.example.test:9443", "auto", "scratch", "AKIDTEST", "SECRETTEST",
            S3Addressing.PATH_STYLE, 10_000L, 30_000L, 64L * 1024 * 1024
        );
        try (var client = new S3ObjectClient(
            config, () -> Instant.parse("2026-07-05T12:00:00Z"), (millis, continuation) -> Unit.INSTANCE
        )) {
            var request = client.signedRequest$com_plainbase_server(
                new HttpMethod("PUT"), "dir/sp ace & ガ.md", List.of(), Map.of("If-None-Match", "*"),
                "# created\n".getBytes(StandardCharsets.UTF_8), "text/markdown;charset=UTF-8", null
            );
            Files.writeString(Path.of(args[0]), request.getAuthorization() + "\n", StandardCharsets.UTF_8);
            if (args.length == 3) {
                var extra = new LinkedHashMap<String, String>();
                var rows = Files.readAllLines(Path.of(args[1]));
                if (rows.size() != 6) throw new AssertionError("header fixture count");
                for (var row : rows) {
                    var pair = row.split("\t", -1);
                    extra.put(pair[0], pair[1]);
                }
                var duplicate = client.signedRequest$com_plainbase_server(
                    new HttpMethod("PUT"), "dir/sp ace & ガ.md", List.of(), extra,
                    "# created\n".getBytes(StandardCharsets.UTF_8), "text/markdown;charset=UTF-8", null
                );
                Files.writeString(Path.of(args[2]), duplicate.getAuthorization() + "\n", StandardCharsets.UTF_8);
            }
        }
    }
}
