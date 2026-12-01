import com.plainbase.frameworks.protocol.RestJsonKt;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.LinkedHashSet;
import java.util.Random;
import kotlinx.serialization.json.JsonElement;

/**
 * Regenerate from the workspace root with the compiled Kotlin server and its pinned runtime:
 * set JSON_TREE_ORACLE_CP to server/build/classes/kotlin/main plus the Gradle-cache jars for
 * kotlin-stdlib 2.4.20 and kotlinx-serialization-{core,json}-jvm 1.11.0, separated by colons.
 * java -cp "$JSON_TREE_ORACLE_CP" server-rs/crates/plainbase-protocol/tests/fixtures/json-tree/JsonTreeOracle.java \
 *     server-rs/crates/plainbase-protocol/tests/fixtures/json-tree/oracle.tsv
 * The command keeps all 962 fixed inputs and the first 300 distinct random inputs not in the
 * fixed set, in original generation order (1,262 cases). Reduction is automatic and preserves
 * the original rows byte for byte; the numeric supplement is not reduced.
 * Add a second argument "numbers" and use numbers.tsv as the output for the numeric supplement.
 * Inputs and outputs are UTF-16 hex so lone surrogates survive without replacement.
 */
public class JsonTreeOracle {
    static String hex(String value) {
        var out = new StringBuilder();
        for (char unit : value.toCharArray()) out.append(String.format("%04x", (int) unit));
        return out.toString();
    }

    public static void main(String[] args) throws Exception {
        var cases = new LinkedHashSet<String>();
        String[] atoms = {"", "null", "NULL", "true", "false", "True", "1e2", "1E2", "-0", "01",
            "+1", "1.", ".1", "1e", "NaN", "Infinity", "undefined", "abc", "a:b", "a\\b",
            "\"a\"", "\"\\uD800\"", "\"\\uDC00\"", "\"\\uD83D\\uDE00\"", "\"😀\"",
            "\"\\u0000\\n\\t\\/\"", "\"\\x00\"", "\"\\u123\"", "\"unterminated", "\"a\nb\"",
            "\"a\u0000b\"", "\"a\u2028b\"", "[1,]", "[,1]", "[1 2]", "{a:1}", "{\"a\":1,}",
            "{\"z\":1,\"a\":2,\"z\":3}", "{\"\\uD800\":1}", "[]", "{}", ":", ",", "]", "}"};
        String[] spaces = {"", " ", "\t", "\r\n", "\f", "\u000b", "\u001c", "\u0085", "\u00a0", "\ufeff"};
        for (String atom : atoms) {
            cases.add(atom);
            cases.add("[" + atom + "]");
            cases.add("{\"x\":" + atom + "}");
            cases.add("{" + atom + ":0}");
            for (String space : spaces) cases.add(space + atom + space);
        }
        var fixed = new LinkedHashSet<>(cases);
        var random = new Random(20261112);
        String alphabet = "{}[],:\\\" \t\r\n012eE-+nultrfase/abc";
        for (int n = 0; n < 12000; n++) {
            var value = new StringBuilder();
            for (int i = random.nextInt(32); i > 0; i--) value.append(alphabet.charAt(random.nextInt(alphabet.length())));
            cases.add(value.toString());
            String atom = atoms[random.nextInt(atoms.length)];
            cases.add("[" + atom + "," + value + "]");
        }
        for (int c = 0; c < 128; c++) {
            fixed.add("\"a" + (char)c + "b\"");
            fixed.add("a" + (char)c + "b");
            fixed.add("[a" + (char)c + "b]");
        }
        cases.addAll(fixed);
        if (args.length > 1 && args[1].equals("numbers")) {
            cases.clear();
            String[] numbers = {"-0", "-0.0", "+001", "9223372036854775807", "9223372036854775808",
                "18446744073709551615", "18446744073709551616", "١٢", "+１８４４６７４４０７３７０９５５１６１５",
                "0.001", "0.0001", "1e7", "1e6", "1f", "0x1.8p1", "0x1p-1074", "1e-323", "1e-322",
                "0x0.00000000000008p-1022", "0x0.000000000000080000001p-1022",
                "0x1.fffffffffffff8p1023", "0x1.00000000000008p0", "0x1.000000000000080001p0",
                "0x1p999999999999999999999", "0x1p-999999999999999999999", "0x.p1", "0x1p+", "0x1p1.0",
                "NaN", "+NaN", "-NaN", "Infinity", "-Infinity", "1e9999", "1e-9999", "inf", "nan", "NaNf"};
            for (String value : numbers) cases.add(value);
            random = new Random(20261112);
            for (int n = 0; n < 512; n++) {
                double value = Double.longBitsToDouble(random.nextLong());
                cases.add(Double.toString(value));
                cases.add(Double.toHexString(value));
            }
        } else {
            int randomCount = 0;
            for (var iterator = cases.iterator(); iterator.hasNext();) {
                if (!fixed.contains(iterator.next()) && randomCount++ >= 300) iterator.remove();
            }
        }
        var rows = new StringBuilder("# UTF-16 hex input\tparse A/R\tUTF-16 hex tree.toString\tencode A/R\tUTF-16 hex encoded output; seed 20261112\n");
        for (String input : cases) {
            try {
                var tree = RestJsonKt.getRestJson().parseToJsonElement(input);
                rows.append(hex(input)).append("\tA\t").append(hex(tree.toString()));
                try {
                    String output = RestJsonKt.getRestJson().encodeToString(JsonElement.Companion.serializer(), tree);
                    rows.append("\tA\t").append(hex(output)).append('\n');
                } catch (Exception failure) {
                    rows.append("\tR\t\n");
                }
            } catch (Exception failure) {
                rows.append(hex(input)).append("\tR\t\t\t\n");
            }
        }
        Files.writeString(Path.of(args[0]), rows);
        System.out.println("Wrote " + cases.size() + " differential cases");
    }
}
