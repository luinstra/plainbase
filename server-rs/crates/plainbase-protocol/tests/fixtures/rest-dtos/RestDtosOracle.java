import com.plainbase.domain.content.TreePath;
import com.plainbase.domain.model.WriteOutcome;
import com.plainbase.frameworks.ktor.dto.WriteDtosKt;
import com.plainbase.frameworks.protocol.RestJsonKt;
import java.lang.reflect.InvocationTargetException;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import kotlinx.serialization.KSerializer;
import kotlinx.serialization.json.*;

/**
 * Regenerate from the workspace root. ORACLE_CP contains compiled server classes and the pinned
 * kotlin-stdlib 2.4.20, kotlinx-serialization-core-jvm and kotlinx-serialization-json-jvm 1.11.0,
 * and ktor-http-jvm 3.5.2 jars.
 * java -cp "$ORACLE_CP" server-rs/crates/plainbase-protocol/tests/fixtures/rest-dtos/RestDtosOracle.java \
 *   server-rs/crates/plainbase-protocol/tests/fixtures/rest-dtos
 * The DTO rows decode supplied values with the actual generated Kotlin serializers, then re-encode
 * with RestJson. Outcome rows call the actual PUT mapper, including its thrown validation failures.
 * Shared rows load the original frontend wire golden in place, without copying its values here.
 */
public class RestDtosOracle {
    static String text(JsonObject o, String key) {
        JsonElement value = o.get(key);
        return value == null || value == JsonNull.INSTANCE ? null : ((JsonPrimitive) value).getContent();
    }
    static WriteOutcome outcome(JsonObject o) throws Exception {
        String kind = text(o, "kind");
        String path = text(o, "path");
        return switch (kind) {
            case "written" -> new WriteOutcome.Written(text(o, "hash"), text(o, "commit"));
            case "unindexed" -> new WriteOutcome.WrittenButUnindexed(text(o, "hash"), text(o, "cause"));
            case "conflict" -> new WriteOutcome.Conflict(text(o, "reason"),
                text(o, "content"), text(o, "hash"), path == null ? null : TreePath.Companion.require(path));
            case "unsupported" -> new WriteOutcome.UnsupportedEdit(text(o, "field"));
            case "unreadable" -> new WriteOutcome.Unreadable(text(o, "cause"));
            case "exists" -> new WriteOutcome.AlreadyExists(TreePath.Companion.require(path));
            case "invalid" -> new WriteOutcome.InvalidLocation(text(o, "reason"));
            case "slug" -> new WriteOutcome.SlugConflict(text(o, "url"));
            default -> throw new IllegalStateException(kind);
        };
    }
    @SuppressWarnings({"rawtypes", "unchecked"})
    public static void main(String[] args) throws Exception {
        Path dir = Path.of(args[0]);
        JsonArray cases = (JsonArray) RestJsonKt.getRestJson().parseToJsonElement(Files.readString(dir.resolve("cases.json")));
        JsonObject shared = (JsonObject) RestJsonKt.getRestJson().parseToJsonElement(Files.readString(
            dir.resolve("../../../../../../frontend/src/api/__fixtures__/wire-golden.json")));
        var lines = new ArrayList<String>();
        lines.add("# name\tstatus\tencoded body or validation error");
        for (JsonElement element : cases) {
            JsonObject c = (JsonObject) element;
            String name = text(c, "name");
            try {
                if (c.containsKey("outcome")) {
                    var wire = WriteDtosKt.toWire(outcome((JsonObject) c.get("outcome")), text(c, "submitted"));
                    lines.add(name + "\t" + wire.getStatus().getValue() + "\t" + quoted(wire.encode()));
                } else {
                    Class<?> type = Class.forName("com.plainbase.frameworks.ktor.dto." + text(c, "class"));
                    Object companion = type.getField("Companion").get(null);
                    KSerializer serializer = (KSerializer) companion.getClass().getMethod("serializer").invoke(companion);
                    JsonElement input = c.containsKey("shared") ? shared.get(text(c, "shared")) : c.get("input");
                    Object value = RestJsonKt.getRestJson().decodeFromString(serializer, input.toString());
                    lines.add(name + "\t0\t" + quoted(RestJsonKt.getRestJson().encodeToString(serializer, value)));
                }
            } catch (Exception failure) {
                Throwable cause = failure;
                while (cause instanceof InvocationTargetException) cause = cause.getCause();
                lines.add(name + "\terror\t" + quoted(cause.getMessage()));
            }
        }
        Files.write(dir.resolve("oracle.tsv"), lines);
        System.out.println(cases.size() + " cases");
    }
    static String quoted(String text) {
        return JsonElementKt.JsonPrimitive(text).toString().replace("\u2014", "\\u2014");
    }
}
