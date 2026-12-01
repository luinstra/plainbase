import com.plainbase.frameworks.protocol.DiscussionRequestInvalid;
import com.plainbase.frameworks.protocol.DiscussionRequestParser;
import com.plainbase.frameworks.protocol.RestJsonKt;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.List;
import kotlinx.serialization.json.JsonElement;

/**
 * Regenerate from the workspace root with the compiled Kotlin server and its pinned runtime:
 * set ORACLE_CP to server/build/classes/kotlin/main plus the Gradle-cache jars for kotlin-stdlib 2.4.20 and
 * kotlinx-serialization-{core,json}-jvm 1.11.0, separated by colons.
 * java -cp "$ORACLE_CP" \
 *     server-rs/crates/plainbase-protocol/tests/fixtures/discussion-request-parser/DiscussionRequestParserOracle.java \
 *     server-rs/crates/plainbase-protocol/tests/fixtures/discussion-request-parser/oracle.tsv
 *
 * Columns: operation, maxWriteBodyBytes, head, pad, count, tail, outcome. The request text is
 * head + pad repeated count times + tail, so requests at the 524,288-byte cap stay small on disk.
 * Outcomes: "ok <Kotlin toString of the result>", "refused <status> <code> <message>",
 * "failed <exception simple name>" for any other exception, or "unparsed" when RestJson refuses the text.
 */
public class DiscussionRequestParserOracle {
    static final String HASH = "sha256:" + "a".repeat(64);
    static final String ID = "01900000-0000-7000-8000-000000000001";
    static final long CAP = 524_288;
    static final DiscussionRequestParser PARSER = DiscussionRequestParser.INSTANCE;

    record Case(String op, long max, String head, String pad, int count, String tail) {
        String text() { return head + pad.repeat(count) + tail; }
    }

    static JsonElement json(String text) { return RestJsonKt.getRestJson().parseToJsonElement(text); }

    static String outcome(Case c) {
        try {
            if (c.op.equals("mcpPreflightAbsent")) {
                PARSER.mcpPreflight(null, c.max);
                return "ok";
            }
            JsonElement element;
            try {
                element = json(c.text());
            } catch (Exception e) {
                return "unparsed";
            }
            String rendered = switch (c.op) {
                case "preview" -> String.valueOf(PARSER.preview(element));
                case "start" -> String.valueOf(PARSER.start(element));
                case "body" -> PARSER.body(element);
                case "mcpList" -> String.valueOf(PARSER.mcpList(element));
                case "mcpGet" -> String.valueOf(PARSER.mcpGet(element));
                case "mcpStart" -> String.valueOf(PARSER.mcpStart(element));
                case "mcpComment" -> String.valueOf(PARSER.mcpComment(element));
                case "mcpPreflight" -> {
                    PARSER.mcpPreflight(element, c.max);
                    yield null;
                }
                case "validUnicode" -> {
                    PARSER.validUnicode(element);
                    yield null;
                }
                default -> throw new IllegalStateException(c.op);
            };
            return rendered == null ? "ok" : "ok " + rendered;
        } catch (DiscussionRequestInvalid e) {
            return "refused " + e.getStatus() + " " + e.getCode() + " " + e.getMessage();
        } catch (Exception e) {
            return "failed " + e.getClass().getSimpleName();
        }
    }

    static int encodedLength(String text) {
        String encoded = RestJsonKt.getRestJson().encodeToString(JsonElement.Companion.serializer(), json(text));
        return encoded.getBytes(StandardCharsets.UTF_8).length;
    }

    static Case plain(String op, String text) { return new Case(op, 0, text, "", 0, ""); }

    public static void main(String[] args) throws Exception {
        var cases = new ArrayList<Case>();
        String[] spellings = {"-0", "0", "00", "1", "01", "+1", "-1", "1.0", "1.", ".1", "0.0", "-0.0", "1e0", "1E0",
            "1e2", "1E2", "1e+2", "1e-2", "49", "50", "51", "200", "201", "2147483647", "2147483648", "9999999999",
            "10000000000", "00000000001", "18446744073709551616", "1e9999", "NaN", "Infinity", "-Infinity", "true",
            "null", "\"1\"", "\"-0\"", "\u0661", "0x1", "1f", "1_0"};
        String quote = "{\"kind\":\"quote\",\"content_hash\":\"" + HASH + "\",\"selected_text\":\"t\",";
        for (String x : spellings) {
            cases.add(plain("preview", quote + "\"block_start\":" + x + ",\"block_end\":9999999999}"));
            cases.add(plain("preview", quote + "\"block_start\":0,\"block_end\":" + x + "}"));
            cases.add(plain("mcpList", "{\"root\":\"docs\",\"limit\":" + x + "}"));
            cases.add(plain("mcpList", "{\"page_id\":\"" + ID + "\",\"limit\":" + x + "}"));
            cases.add(plain("mcpGet", "{\"id\":\"" + ID + "\",\"limit\":" + x + "}"));
            String sized = "{\"limit\":" + x + ",\"body\":\"t\"}";
            int encoded;
            try {
                encoded = encodedLength(sized);
            } catch (Exception e) {
                cases.add(new Case("mcpPreflight", 4096, sized, "", 0, ""));
                continue;
            }
            cases.add(new Case("mcpPreflight", encoded, sized, "", 0, ""));
            cases.add(new Case("mcpPreflight", encoded - 1, sized, "", 0, ""));
        }
        // The real envelope cap: max above it so minOf picks the cap, and padding that puts the encoding at it and one past.
        for (String x : new String[] {"1e2", "1E2", "-0", "00000000001", "1"}) {
            String head = "{\"limit\":" + x + ",\"body\":\"";
            String tail = "\"}";
            int base = encodedLength(head + tail);
            int count = (int) (CAP - base);
            cases.add(new Case("mcpPreflight", 2 * CAP, head, "a", count, tail));
            cases.add(new Case("mcpPreflight", 2 * CAP, head, "a", count + 1, tail));
        }
        cases.add(new Case("mcpPreflightAbsent", 1, "", "", 0, ""));
        cases.add(new Case("mcpPreflightAbsent", 2, "", "", 0, ""));
        cases.add(new Case("mcpPreflight", 4096, "[]", "", 0, ""));
        cases.add(new Case("mcpPreflight", 4096, "null", "", 0, ""));

        String page = "{\"kind\":\"page\",\"content_hash\":\"" + HASH + "\"}";
        // Refusal order around unpaired surrogates, reached by direct calls that skip validUnicode.
        cases.add(plain("start", "{\"anchor\":" + page + ",\"body\":\"\\uD800\"}"));
        cases.add(plain("start", "{\"anchor\":{\"kind\":\"\\uD800\",\"content_hash\":\"" + HASH + "\"},\"body\":\"\\uD800\"}"));
        cases.add(plain("start", "{\"anchor\":{\"kind\":\"quote\",\"content_hash\":\"" + HASH
            + "\",\"selected_text\":\"\\uDC00\",\"block_start\":5,\"block_end\":1},\"body\":\"x\"}"));
        cases.add(plain("start", "{\"anchor\":{\"kind\":\"quote\",\"content_hash\":\"" + HASH
            + "\",\"selected_text\":\"\\uDC00\",\"block_start\":1,\"block_end\":5},\"body\":\"\\uD800\"}"));
        cases.add(plain("preview", "{\"kind\":\"quote\",\"content_hash\":\"" + HASH + "\",\"selected_text\":\"\\uDC00\"}"));
        cases.add(plain("preview", "{\"kind\":\"quote\",\"content_hash\":\"sha256:\\uD800" + "a".repeat(63)
            + "\",\"selected_text\":\"\\uDC00\"}"));
        cases.add(plain("body", "{\"body\":\"\\uD800 \"}"));
        cases.add(plain("body", "{\"body\":\" \\u001c\\u001f \"}"));
        cases.add(plain("body", "{\"body\":\"\\u0085\"}"));
        cases.add(plain("body", "{\"body\":\"  \u00e9 \ud83d\ude00  \"}"));
        cases.add(plain("mcpList", "{\"page_id\":\"\\uD800\"}"));
        cases.add(plain("mcpList", "{\"root\":\"\\uD800\"}"));
        cases.add(plain("mcpList", "{\"root\":\"docs\",\"state\":\"\\uD800\"}"));
        cases.add(plain("mcpList", "{\"root\":\"docs\",\"cursor\":\"\\uD800\"}"));
        cases.add(plain("mcpList", "{\"root\":\"docs\",\"cursor\":\"" + ID + "\",\"state\":\"exact\",\"limit\":7}"));
        cases.add(plain("mcpList", "{\"root\":\"docs\",\"limit\":null}"));
        cases.add(plain("mcpList", "{\"root\":\"docs\",\"cursor\":null}"));
        cases.add(plain("mcpList", "{\"root\":null}"));
        cases.add(plain("mcpGet", "{\"id\":\"\\uD800\"}"));
        cases.add(plain("mcpGet", "{\"id\":\"" + ID + "\",\"root\":\"docs\",\"cursor\":\"" + ID + "\",\"limit\":3}"));
        cases.add(plain("mcpStart", "{\"page_id\":\"\\uD800\",\"anchor\":" + page + ",\"body\":\"\\uD800\"}"));
        cases.add(plain("mcpStart", "{\"page_id\":\"" + ID + "\",\"root\":\"docs\",\"anchor\":{\"kind\":\"quote\",\"content_hash\":\""
            + HASH + "\",\"selected_text\":\"\ud83d\ude00\",\"block_start\":2,\"block_end\":6},\"body\":\" hi \"}"));
        cases.add(plain("mcpComment", "{\"id\":\"" + ID + "\",\"body\":\"\\uDC00\"}"));
        cases.add(plain("mcpComment", "{\"id\":\"" + ID + "\",\"root\":\"docs\",\"body\":\"reply\"}"));
        String deep = "[".repeat(64) + "]".repeat(64);
        cases.add(plain("validUnicode", "{\"x\":\"\\uD800\",\"y\":" + deep + "}"));
        cases.add(plain("validUnicode", "{\"y\":" + deep + ",\"x\":\"\\uD800\"}"));
        cases.add(plain("validUnicode", "{\"a\":[{\"\\uD800\":1}],\"b\":\"\\uDC00\"}"));

        List<String> lines = new ArrayList<>();
        lines.add("# Generated by DiscussionRequestParserOracle.java; see its header to regenerate.");
        lines.add("# op\tmax\thead\tpad\tcount\ttail\toutcome");
        for (Case c : cases) {
            String row = String.join("\t", c.op, Long.toString(c.max), c.head, c.pad, Integer.toString(c.count), c.tail,
                outcome(c));
            if (row.chars().filter(ch -> ch == '\t').count() != 6 || row.contains("\n") || row.contains("\r")) {
                throw new IllegalStateException("row would not survive TSV: " + row);
            }
            lines.add(row);
        }
        Files.write(Path.of(args[0]), lines, StandardCharsets.UTF_8);
        System.out.println(cases.size() + " cases");
    }
}
