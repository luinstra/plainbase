// Regenerate with the pinned kotlinx-serialization JSON/core and Kotlin stdlib jars on the classpath:
// java -cp "$MIRROR_ORACLE_CP" NumberOracle.java > numbers.tsv
// MIRROR_ORACLE_CP contains kotlinx-serialization-json-jvm/core-jvm 1.11.0 and kotlin-stdlib 2.4.20.
// This exercises the same Int serializer used for the persisted document's version.
import kotlinx.serialization.internal.IntSerializer;
import kotlinx.serialization.json.Json;

class NumberOracle {
    public static void main(String[] args) {
        System.out.println("# JSON version token\tdecoded-int-or-error");
        for (String input : new String[] {"1", "\"1\"", "1e0", "1.0", "\"+1\"", "\"01\"", "\"1e0\"", "10e-1", "11e-1", "1e-1", "2147483648", "\" 1\"", "\"١\"", "true", "null", "-1", "-0", "0e99", "1e2147483648"}) {
            String output;
            try { output = Json.Default.decodeFromString(IntSerializer.INSTANCE, input).toString(); }
            catch (Exception error) { output = "error"; }
            System.out.println(input + "\t" + output);
        }
    }
}
