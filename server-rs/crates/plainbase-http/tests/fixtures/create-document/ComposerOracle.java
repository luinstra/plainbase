import com.plainbase.frameworks.ktor.routes.CreateDocumentComposerKt;
import com.plainbase.frameworks.ktor.routes.CreateDocumentValidationKt;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.HexFormat;

/**
 * Regenerate from the repository root, without Gradle:
 * 1. Set COMPILER_CP to cached kotlin-compiler-embeddable, kotlin-stdlib, kotlin-script-runtime,
 *    kotlin-reflect, kotlinx-coroutines-core-jvm and annotations jars, separated by colons.
 *    Set LIB_CP to the kotlin-stdlib and annotations jars. Use matching Kotlin 2.4.20 compiler/stdlib.
 * 2. Run (as one command): java -cp "$COMPILER_CP" org.jetbrains.kotlin.cli.jvm.K2JVMCompiler
 *    -no-stdlib -no-reflect -classpath "$LIB_CP" -d server-rs/target/ht-auth-oracle
 *    server/src/main/kotlin/com/plainbase/frameworks/ktor/routes/CreateDocumentComposer.kt
 *    server/src/main/kotlin/com/plainbase/frameworks/ktor/routes/CreateDocumentValidation.kt
 * 3. Run (as one command): java --class-path "server-rs/target/ht-auth-oracle:$LIB_CP"
 *    server-rs/crates/plainbase-http/tests/fixtures/create-document/ComposerOracle.java
 *    server-rs/crates/plainbase-http/tests/fixtures/create-document
 *
 * cases.tsv columns: name, id, title, slug, body, type. Strings are hex UTF-16 units; '-' is null.
 * corpus.tsv appends the invalid field ('-' means none) and UTF-8 bytes in hex ('!' means rejected).
 * Calls the actual Kotlin code, including the JDK encoder's legacy lone-surrogate replacement.
 */
class ComposerOracle {
    private static String decode(String hex) {
        if (hex.equals("-")) return null;
        var result = new StringBuilder();
        for (int i = 0; i < hex.length(); i += 4) {
            result.append((char) Integer.parseInt(hex.substring(i, i + 4), 16));
        }
        return result.toString();
    }

    public static void main(String[] args) throws Exception {
        var directory = Path.of(args[0]);
        var output = new StringBuilder();
        int count = 0;
        for (String row : Files.readAllLines(directory.resolve("cases.tsv"))) {
            var cells = row.split("\t", -1);
            if (cells.length != 6) throw new IllegalArgumentException("Expected six columns");
            var id = decode(cells[1]);
            var title = decode(cells[2]);
            var slug = decode(cells[3]);
            var body = decode(cells[4]);
            var type = decode(cells[5]);
            var invalid = type == null ? null
                : CreateDocumentValidationKt.invalidTypedCreateField(title, slug, type, body);
            String bytes;
            try {
                bytes = HexFormat.of().formatHex(
                    CreateDocumentComposerKt.composeDocument(id, title, slug, body, type));
            } catch (IllegalArgumentException failure) {
                if (!failure.getMessage().equals("Invalid typed document input")) throw failure;
                bytes = "!";
            }
            output.append(row).append('\t').append(invalid == null ? "-" : invalid)
                .append('\t').append(bytes).append('\n');
            count++;
        }
        Files.writeString(directory.resolve("corpus.tsv"), output);
        System.out.println("Wrote " + count + " Kotlin composer/validator oracle cases");
    }
}
