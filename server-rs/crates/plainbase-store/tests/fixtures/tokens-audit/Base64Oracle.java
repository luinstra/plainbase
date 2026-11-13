import java.nio.file.Files;
import java.nio.file.Path;
import kotlin.io.encoding.Base64;

/**
 * Regenerate the outcome column using Kotlin stdlib 2.4.20, without compiling or changing Kotlin sources.
 * From the crate root, set KOTLIN_STDLIB to that version's installed jar and run:
 * java -cp "$KOTLIN_STDLIB" tests/fixtures/tokens-audit/Base64Oracle.java \
 *   tests/fixtures/tokens-audit/stored-keys.tsv > tests/fixtures/tokens-audit/stored-keys.regenerated.tsv
 * Compare the output with stored-keys.tsv, then replace the latter only if intentionally refreshing the corpus.
 */
class Base64Oracle {
    public static void main(String[] args) throws Exception {
        var base64 = Base64.Default.getUrlSafe().withPadding(Base64.PaddingOption.ABSENT);
        var lines = Files.readAllLines(Path.of(args[0]));
        System.out.println(lines.getFirst());
        for (var line : lines.subList(1, lines.size())) {
            var fields = line.split("\t", -1);
            boolean keep;
            try {
                keep = base64.decode(fields[1], 0, fields[1].length()).length == 32;
            } catch (IllegalArgumentException failure) {
                keep = false;
            }
            System.out.println(fields[0] + "\t" + fields[1] + "\t" + (keep ? "keep" : "regenerate"));
        }
    }
}
