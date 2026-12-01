// Regenerate from this directory with the compiled Kotlin server and its runtime jars:
// java -cp "$MIRROR_ORACLE_CP" DupOracle.java > duplicates.json
// MIRROR_ORACLE_CP contains server/build/classes/kotlin/main, kotlinx-serialization-json-jvm/core-jvm
// 1.11.0 and kotlin-stdlib 2.4.20. The generated Document serializer is the persisted schema oracle.
import kotlinx.serialization.KSerializer;
import kotlinx.serialization.internal.StringSerializer;
import kotlinx.serialization.json.Json;

class DupOracle {
    @SuppressWarnings("unchecked")
    public static void main(String[] args) throws Exception {
        var field = Class.forName("com.plainbase.frameworks.objectstore.MirrorState$Document$$serializer")
            .getDeclaredField("INSTANCE");
        field.setAccessible(true);
        var serializer = (KSerializer<Object>) field.get(null);
        String[] docs = {
            "{\"version\":99,\"version\":1,\"entries\":{\"z.md\":\"first\"},\"entries\":{\"a.md\":\"second\",\"z.md\":\"updated\"}}",
            "{\"version\":1,\"entries\":{\"z.md\":\"first\",\"a.md\":\"second\",\"z.md\":\"updated\"}}",
            "{\"version\":1,\"entries\":{\"a.md\":null,\"a.md\":\"hidden\"}}",
            "{\"version\":1,\"entries\":{\"a.md\":null},\"entries\":{\"a.md\":\"hidden\"}}",
            "{\"version\":1,\"entries\":{\"x.md\":\"1\"},\"entries\":{\"y.md\":\"2\"}}",
            "{\"version\":1,\"entries\":{\"../x\":\"1\"},\"entries\":{\"y.md\":\"2\"}}",
            "{\"version\":1,\"entries\":{\"x.md\":\"1\"},\"entries\":{}}",
        };
        System.out.println("[");
        for (int i = 0; i < docs.length; i++) {
            String output;
            try {
                Object document = Json.Default.decodeFromString(serializer, docs[i]);
                output = quote(Json.Default.encodeToString(serializer, document));
            } catch (Exception error) {
                output = "null";
            }
            System.out.println("  {\"input\":" + quote(docs[i]) + ",\"output\":" + output + "}"
                + (i + 1 < docs.length ? "," : ""));
        }
        System.out.println("]");
    }

    private static String quote(String text) {
        return Json.Default.encodeToString(StringSerializer.INSTANCE, text);
    }
}
