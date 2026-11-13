import com.plainbase.frameworks.protocol.CitationDto;
import com.plainbase.frameworks.protocol.HighlightDto;
import com.plainbase.frameworks.protocol.RestJsonKt;
import com.plainbase.frameworks.protocol.SearchHitDto;
import com.plainbase.frameworks.protocol.SearchResponse;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.List;
import kotlinx.serialization.SerializationException;
import kotlinx.serialization.json.JsonArray;
import kotlinx.serialization.json.JsonElement;
import kotlinx.serialization.json.JsonNull;
import kotlinx.serialization.json.JsonObject;
import kotlinx.serialization.json.JsonPrimitive;

/**
 * Regenerate from the workspace root, without a build:
 * Set ORACLE_CP to the main checkout's server/build/classes/kotlin/main plus the Gradle-cache jars for
 * kotlin-stdlib 2.4.20 and kotlinx-serialization-{core,json}-jvm 1.11.0, separated by colons. Use JDK 25:
 * java -cp "$ORACLE_CP" server-rs/crates/plainbase-protocol/tests/fixtures/search-dtos/SearchDtosOracle.java
 *
 * cases.json contains response fields with scores as raw IEEE-754 hex bits, avoiding decimal parser rounding.
 * oracle.tsv contains the case name and exact RestJson.encodeToString bytes, or the first refusal-message line.
 * Citation URIs use the domain's root-qualified form; root itself is not a citation wire field.
 */
public class SearchDtosOracle {
    static String text(JsonObject object, String key) {
        JsonElement value = object.get(key);
        return value == JsonNull.INSTANCE ? null : ((JsonPrimitive) value).getContent();
    }

    static int integer(JsonObject object, String key) {
        return Integer.parseInt(text(object, key));
    }

    static SearchHitDto hit(JsonObject object) {
        List<String> headings = new ArrayList<>();
        for (JsonElement value : (JsonArray) object.get("heading_path")) {
            headings.add(((JsonPrimitive) value).getContent());
        }
        List<HighlightDto> highlights = new ArrayList<>();
        for (JsonElement value : (JsonArray) object.get("highlights")) {
            JsonObject range = (JsonObject) value;
            highlights.add(new HighlightDto(integer(range, "start"), integer(range, "end")));
        }
        JsonObject citation = (JsonObject) object.get("citation");
        String heading = text(citation, "heading_id");
        String uri = "plainbase://" + text(citation, "root") + "/" + text(citation, "page_id")
            + (heading == null ? "" : "#" + heading) + "@" + text(citation, "content_hash");
        return new SearchHitDto(
            text(object, "page_id"), text(object, "root"), text(object, "path"), text(object, "url"),
            text(object, "title"), text(object, "heading_id"), text(object, "heading_text"), headings,
            text(object, "snippet"), highlights,
            Double.longBitsToDouble(Long.parseUnsignedLong(text(object, "score_bits"), 16)),
            new CitationDto(text(citation, "page_id"), heading, text(citation, "path"),
                text(citation, "content_hash"), text(citation, "commit"), uri)
        );
    }

    public static void main(String[] args) throws Exception {
        Path directory = Path.of("server-rs/crates/plainbase-protocol/tests/fixtures/search-dtos");
        JsonArray cases = (JsonArray) RestJsonKt.getRestJson().parseToJsonElement(
            Files.readString(directory.resolve("cases.json"), StandardCharsets.UTF_8));
        List<String> rows = new ArrayList<>();
        for (JsonElement entry : cases) {
            JsonObject test = (JsonObject) entry;
            JsonObject value = (JsonObject) test.get("value");
            List<SearchHitDto> hits = new ArrayList<>();
            for (JsonElement item : (JsonArray) value.get("hits")) hits.add(hit((JsonObject) item));
            SearchResponse response = new SearchResponse(text(value, "query"), text(value, "engine"),
                integer(value, "limit"), integer(value, "offset"), Long.parseLong(text(value, "total")), hits);
            String result;
            try {
                result = RestJsonKt.getRestJson().encodeToString(SearchResponse.Companion.serializer(), response);
            } catch (SerializationException error) {
                // The diagnostic's partial JSON is encoder state, so compare the stable first line only.
                result = "error:" + error.getMessage().split("\n", 2)[0];
            }
            if (result.contains("\t") || result.contains("\n") || result.contains("\r")) {
                throw new IllegalStateException("output cannot be represented as one TSV row");
            }
            rows.add(text(test, "name") + "\t" + result);
        }
        if (rows.size() != 22) throw new IllegalStateException("unexpected case count: " + rows.size());
        Files.write(directory.resolve("oracle.tsv"), rows, StandardCharsets.UTF_8);
        System.out.println("Wrote " + rows.size() + " search response cases");
    }
}
