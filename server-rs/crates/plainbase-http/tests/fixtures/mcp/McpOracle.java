// Regenerate with: bash server-rs/crates/plainbase-http/tests/fixtures/mcp/regenerate.sh
// Reads the compiled Kotlin constants and getters. Schemas are encoded with the SDK's McpJson
// (explicitNulls = false), the encoder its SSE transport uses for tools/list; the ambiguity body uses RestJson.
// inventory.json freezes McpSurfaceTest's names/absent lists; ambiguity-input.tsv freezes
// McpAmbiguousDtoNativeTest's input fields. Update those from their Kotlin tests if the contract changes.
import com.plainbase.frameworks.mcp.McpTools;
import com.plainbase.frameworks.mcp.McpToolsKt;
import com.plainbase.frameworks.mcp.McpAmbiguousCandidate;
import com.plainbase.frameworks.mcp.McpAmbiguousResponse;
import com.plainbase.frameworks.protocol.RestJsonKt;
import io.modelcontextprotocol.kotlin.sdk.types.JsonUtilsKt;
import io.modelcontextprotocol.kotlin.sdk.types.ToolSchema;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;

public class McpOracle {
    public static void main(String[] args) throws Exception {
        var directory = Path.of(args[0]);
        var schemas = new StringBuilder();
        for (String name : McpTools.INSTANCE.getALL()) {
            var camel = new StringBuilder();
            boolean uppercase = false;
            for (char c : name.toCharArray()) {
                if (c == '_') { uppercase = true; continue; }
                camel.append(uppercase ? Character.toUpperCase(c) : c);
                uppercase = false;
            }
            String getter = "get" + Character.toUpperCase(camel.charAt(0)) + camel.substring(1) + "Schema";
            var schema = (ToolSchema) McpToolsKt.class.getMethod(getter).invoke(null);
            var description = McpToolsKt.class.getField(name.toUpperCase(java.util.Locale.ROOT) + "_DESCRIPTION").get(null);
            schemas.append(name).append('\t').append(description).append('\t')
                .append(JsonUtilsKt.getMcpJson().encodeToString(ToolSchema.Companion.serializer(), schema)).append('\n');
        }
        Files.writeString(directory.resolve("schemas.tsv"), schemas, StandardCharsets.UTF_8);
        var input = Files.readAllLines(directory.resolve("ambiguity-input.tsv"), StandardCharsets.UTF_8);
        var fields = input.getFirst().split("\t");
        var candidates = input.stream().skip(1).map(row -> {
            var pair = row.split("\t");
            return new McpAmbiguousCandidate(pair[0], pair[1]);
        }).toList();
        var response = new McpAmbiguousResponse(fields[0], fields[1], candidates, fields[2]);
        Files.writeString(directory.resolve("ambiguity.json"),
            RestJsonKt.getRestJson().encodeToString(McpAmbiguousResponse.Companion.serializer(), response) + "\n",
            StandardCharsets.UTF_8);
        System.out.println("Wrote " + McpTools.INSTANCE.getALL().size() + " schemas and 1 ambiguity response");
    }
}
