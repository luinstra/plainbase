// Regenerate using the compiled JVM server and its runtime dependencies:
// java --class-path <server-and-runtime-classpath> ParseShaOracle.java > sha-cases.new.tsv
// After success, rename sha-cases.new.tsv over sha-cases.tsv.
// Run from this directory. The checked-in input column is retained; results come from the server itself.
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;

class ParseShaOracle {
    public static void main(String[] args) throws Exception {
        var type = Class.forName("com.plainbase.frameworks.git.GitExecutor");
        var companion = type.getField("Companion").get(null);
        var parse = companion.getClass().getMethod("parseSha", byte[].class);
        // Read before writing stdout, so redirection cannot truncate the input file.
        // Redirect to a temporary file, then rename it over sha-cases.tsv after success.
        for (var line : Files.readAllLines(Path.of("sha-cases.tsv"))) {
            var fields = line.split("\t", -1);
            String input = fields[1].replace("\\r", "\r").replace("\\n", "\n")
                .replace("\\u001c", "\u001c").replace("\\u001f", "\u001f")
                .replace("\\u00a0", "\u00a0").replace("\\u0085", "\u0085");
            var result = parse.invoke(companion, (Object) input.getBytes(StandardCharsets.UTF_8));
            System.out.println(fields[0] + "\t" + fields[1] + "\t" + (result == null ? "-" : result));
        }
    }
}
