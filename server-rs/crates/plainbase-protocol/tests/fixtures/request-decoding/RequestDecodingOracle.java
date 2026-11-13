import com.plainbase.domain.root.RootName;
import com.plainbase.domain.service.ProposeCommand;
import com.plainbase.frameworks.ktor.dto.ChangePasswordRequest;
import com.plainbase.frameworks.ktor.dto.CreatePageRequest;
import com.plainbase.frameworks.ktor.dto.CreateUserRequest;
import com.plainbase.frameworks.ktor.dto.GrantRoleRequest;
import com.plainbase.frameworks.ktor.dto.LoginRequest;
import com.plainbase.frameworks.ktor.dto.MintTokenRequest;
import com.plainbase.frameworks.ktor.dto.RejectChangeRequest;
import com.plainbase.frameworks.ktor.dto.ResetConsumeRequest;
import com.plainbase.frameworks.ktor.dto.SessionRevokeRequest;
import com.plainbase.frameworks.ktor.dto.SetupConsumeRequest;
import com.plainbase.frameworks.protocol.ProposeChangeRequest;
import com.plainbase.frameworks.protocol.ProposeCommandParse;
import com.plainbase.frameworks.protocol.ProposeCommandParserKt;
import com.plainbase.frameworks.protocol.RestJsonKt;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Set;
import kotlinx.serialization.KSerializer;
import kotlinx.serialization.SerializationException;
import kotlinx.serialization.json.Json;
import kotlinx.serialization.json.JsonElement;

/**
 * Regenerate from the workspace root with the compiled Kotlin server and its pinned runtime:
 * set ORACLE_CP to server/build/classes/kotlin/main plus the Gradle-cache jars for kotlin-stdlib 2.4.20 and
 * kotlinx-serialization-{core,json}-jvm 1.11.0, separated by colons.
 * java -cp "$ORACLE_CP" \
 *     server-rs/crates/plainbase-protocol/tests/fixtures/request-decoding/RequestDecodingOracle.java \
 *     server-rs/crates/plainbase-protocol/tests/fixtures/request-decoding
 *
 * Writes three corpora, one per request entry point:
 * - rest.tsv: RestJson.decodeFromString for each REST request DTO (columns: dto, input, outcome);
 * - mcp.tsv: RestJson.parseToJsonElement then decodeFromJsonElement, the MCP propose_change path (same columns);
 * - propose.tsv: decodeFromString of a ProposeChangeRequest, then parseProposeCommand against the roots {docs, archive}
 *   (columns: input, outcome).
 * Inputs are the request text as hex UTF-16 units. Decode outcomes are "refused" (a SerializationException),
 * "unparsed" (mcp.tsv only: the tree reader refused the text), "error <exception>" for any other exception, or
 * "ok" followed by one "wire_name=<hex UTF-16|null>" per field in declaration order. CreatePageRequest is the one
 * request class with all three field kinds (required, nullable with a null default, defaulted to ""), so it stands in
 * for a synthetic class covering every kind.
 * Propose outcomes render every string as the JVM UTF-8 encoder writes it (an unpaired surrogate becomes '?'), with
 * backslash, tab, LF and CR escaped as \\, \t, \n and \r.
 */
public class RequestDecodingOracle {
    enum Kind { REQUIRED, NULLABLE, EMPTY }

    record Field(String wire, String property, Kind kind) {}

    record Dto(String name, KSerializer<?> serializer, List<Field> fields) {}

    static final Json REST = RestJsonKt.getRestJson();

    static Field r(String wire, String property) { return new Field(wire, property, Kind.REQUIRED); }

    static Field n(String wire, String property) { return new Field(wire, property, Kind.NULLABLE); }

    static final Dto PROPOSE = new Dto("ProposeChangeRequest", ProposeChangeRequest.Companion.serializer(), List.of(
        r("operation", "operation"), n("root", "root"), n("page_id", "pageId"), n("base_hash", "baseHash"),
        n("target_path", "targetPath"), r("proposed_content", "proposedContent"), r("rationale", "rationale")));

    static final Dto CREATE_PAGE = new Dto("CreatePageRequest", CreatePageRequest.Companion.serializer(), List.of(
        r("root", "root"), new Field("folder", "folder", Kind.EMPTY), r("title", "title"), n("slug", "slug"),
        n("body", "body"), n("type", "type")));

    static final List<Dto> PINNED = List.of(
        new Dto("LoginRequest", LoginRequest.Companion.serializer(), List.of(r("username", "username"), r("password", "password"))),
        new Dto("SetupConsumeRequest", SetupConsumeRequest.Companion.serializer(),
            List.of(r("token", "token"), r("username", "username"), r("password", "password"))),
        new Dto("ResetConsumeRequest", ResetConsumeRequest.Companion.serializer(),
            List.of(r("token", "token"), r("new_password", "newPassword"))),
        new Dto("ChangePasswordRequest", ChangePasswordRequest.Companion.serializer(),
            List.of(r("current_password", "currentPassword"), r("new_password", "newPassword"))),
        new Dto("CreateUserRequest", CreateUserRequest.Companion.serializer(),
            List.of(r("username", "username"), n("display_name", "displayName"), r("role", "role"))),
        new Dto("SessionRevokeRequest", SessionRevokeRequest.Companion.serializer(), List.of(r("user_id", "userId"))),
        new Dto("MintTokenRequest", MintTokenRequest.Companion.serializer(), List.of(r("label", "label"), r("mode", "mode"))),
        new Dto("GrantRoleRequest", GrantRoleRequest.Companion.serializer(),
            List.of(r("issuer", "issuer"), r("external_id", "externalId"), r("role", "role"))),
        new Dto("RejectChangeRequest", RejectChangeRequest.Companion.serializer(), List.of(n("comment", "comment"))));

    // ---- text generation -------------------------------------------------------------------------------------------

    static String key(String wire) { return "\"" + wire + "\""; }

    static List<String[]> baseMembers(Dto dto) {
        List<String[]> members = new ArrayList<>();
        for (int i = 0; i < dto.fields.size(); i++) members.add(new String[] {key(dto.fields.get(i).wire), "\"v" + i + "\""});
        return members;
    }

    static String obj(List<String[]> members, String separator) {
        StringBuilder out = new StringBuilder("{");
        for (int i = 0; i < members.size(); i++) {
            if (i > 0) out.append(separator);
            out.append(members.get(i)[0]).append(':').append(members.get(i)[1]);
        }
        return out.append('}').toString();
    }

    static String obj(List<String[]> members) { return obj(members, ","); }

    static List<String[]> copy(List<String[]> members) {
        List<String[]> out = new ArrayList<>();
        for (String[] m : members) out.add(m.clone());
        return out;
    }

    static List<String[]> replaced(List<String[]> members, int index, String value) {
        List<String[]> out = copy(members);
        out.get(index)[1] = value;
        return out;
    }

    static List<String[]> without(List<String[]> members, int index) {
        List<String[]> out = copy(members);
        out.remove(index);
        return out;
    }

    static List<String[]> plus(List<String[]> members, String key, String value) {
        List<String[]> out = copy(members);
        out.add(new String[] {key, value});
        return out;
    }

    static List<String[]> first(List<String[]> members, String key, String value) {
        List<String[]> out = copy(members);
        out.add(0, new String[] {key, value});
        return out;
    }

    static final String[] ESCAPES = {
        "\\\"", "\\\\", "\\/", "\\b\\f\\n\\r\\t", "\\u0041", "\\u00e9", "\\u00E9", "\\uD83D\\uDE00", "\\uD800", "\\uDC00",
        "\\uD800x", "\\uDBFF\\uDFFF", "\\uDE00\\uD83D", "\\uD800\\uD800", "\\x", "\\u12", "\\u12G4", "\\'", "\\U0041",
        "\\", "\\u00", "a\\u0000b", "\u007f", "\u00e9", "\ud83d\ude00", "\u2028", "\u00a0", "\ufeff", "a\"b",
    };

    static final String[] SPACES = {" ", "\t", "\n", "\r", "\u000b", "\u000c", "\u00a0", "\ufeff", "\u2028", "\u0000"};

    static final String[] WRONG_TYPES = {"true", "{}", "[]", "abc", "-1", "1.5", "\"5\"", "\"\"", "\" \"", "[\"v\"]"};

    static final String[] NULL_SPELLINGS = {"nullx", "null1", "null ", "NULL", "Null", "nul", "null\u0001", "null\"x\"", "null\u00e9", "null~"};

    static List<String> mutations(Dto dto, boolean full) {
        List<String[]> base = baseMembers(dto);
        Set<String> out = new LinkedHashSet<>();
        out.add(obj(base));
        for (int i = 0; i < dto.fields.size(); i++) {
            String k = key(dto.fields.get(i).wire);
            out.add(obj(without(base, i)));
            out.add(obj(replaced(base, i, "null")));
            out.add(obj(replaced(base, i, "5")));
            if (!full) continue;
            for (String wrong : WRONG_TYPES) out.add(obj(replaced(base, i, wrong)));
            out.add(obj(plus(base, k, "\"second\"")));
            out.add(obj(plus(replaced(base, i, "5"), k, "\"second\"")));
            out.add(obj(plus(base, k, "5")));
            out.add(obj(plus(replaced(base, i, "null"), k, "\"second\"")));
            out.add(obj(plus(base, k, "null")));
            out.add(obj(plus(without(base, i), k, "\"moved\"")));
            if (dto.fields.get(i).kind == Kind.NULLABLE) {
                for (String spelling : NULL_SPELLINGS) out.add(obj(replaced(base, i, spelling)));
            }
        }
        if (!full) return new ArrayList<>(out);
        String firstWire = dto.fields.get(0).wire;
        // Unknown and near-miss keys.
        out.add(obj(first(base, "\"extra\"", "\"x\"")));
        out.add(obj(plus(base, "\"extra\"", "\"x\"")));
        out.add(obj(plus(base, "\"extra\"", "null")));
        out.add(obj(plus(base, "\"extra\"", "{\"a\":[1,2]}")));
        out.add(obj(plus(base, "\"\"", "\"x\"")));
        out.add(obj(plus(base, "\"\\uD800\"", "\"x\"")));
        List<String[]> miscased = copy(base);
        miscased.get(0)[0] = key(Character.toUpperCase(firstWire.charAt(0)) + firstWire.substring(1));
        out.add(obj(miscased));
        List<String[]> escapedKey = copy(base);
        escapedKey.get(0)[0] = "\"" + String.format("\\u%04x", (int) firstWire.charAt(0)) + firstWire.substring(1) + "\"";
        out.add(obj(escapedKey));
        List<String[]> spacedKey = copy(base);
        spacedKey.get(0)[0] = key(firstWire + " ");
        out.add(obj(spacedKey));
        // Comma forms.
        out.add(obj(base, ""));
        out.add(obj(base, " "));
        out.add(obj(base, "\n"));
        out.add(obj(base, ",,"));
        out.add(obj(base, ", ,"));
        out.add("{," + obj(base).substring(1));
        out.add("{ ," + obj(base).substring(1));
        out.add(obj(base).substring(0, obj(base).length() - 1) + ",}");
        out.add(obj(base).substring(0, obj(base).length() - 1) + ", }");
        out.add("{,}");
        // Whitespace classes at every token boundary.
        String first = base.get(0)[0];
        String firstValue = base.get(0)[1];
        for (String space : SPACES) {
            out.add(space + obj(base));
            out.add("{" + space + obj(base).substring(1));
            List<String[]> beforeColon = copy(base);
            beforeColon.get(0)[0] = first + space;
            out.add(obj(beforeColon));
            List<String[]> afterColon = copy(base);
            afterColon.get(0)[1] = space + firstValue;
            out.add(obj(afterColon));
            List<String[]> beforeComma = copy(base);
            beforeComma.get(0)[1] = firstValue + space;
            out.add(obj(beforeComma));
            out.add(obj(base) + space);
        }
        // Top-level shapes.
        StringBuilder array = new StringBuilder("[");
        for (int i = 0; i < base.size(); i++) array.append(i == 0 ? "" : ",").append(base.get(i)[1]);
        for (String top : new String[] {"", " ", "null", "[]", array + "]", "\"s\"", "5", "true", "{}", "{ }", "{\"a\"}",
            "{", "}", "[" + obj(base) + "]"}) {
            out.add(top);
        }
        // Trailing text after the root.
        for (String tail : new String[] {"x", "}", "{}", ",", "]", "\"\"", " \n\t\r", "null", "\u000b"}) out.add(obj(base) + tail);
        // Escapes and raw characters in the first field's value.
        for (String escape : ESCAPES) out.add(obj(replaced(base, 0, "\"" + escape + "\"")));
        for (int c = 0; c < 0x20; c++) out.add(obj(replaced(base, 0, "\"a" + (char) c + "b\"")));
        // Structural damage.
        List<String[]> noColon = copy(base);
        out.add(obj(noColon).replaceFirst(":", " "));
        out.add(obj(noColon).replaceFirst(":", "::"));
        out.add(obj(noColon).replaceFirst("\"" + firstWire + "\"", firstWire));
        out.add(obj(replaced(base, 0, "'v'")));
        out.add(obj(noColon).replaceFirst("\"" + firstWire + "\"", "'" + firstWire + "'"));
        out.add(obj(base).substring(0, obj(base).length() - 2));
        out.add(obj(base).substring(0, obj(base).length() - 1));
        out.add(obj(replaced(base, 0, "\"v0")) + "\"}");
        return new ArrayList<>(out);
    }

    // ---- outcomes --------------------------------------------------------------------------------------------------

    static String hex(String text) {
        StringBuilder out = new StringBuilder();
        for (int i = 0; i < text.length(); i++) out.append(String.format("%04x", (int) text.charAt(i)));
        return out.toString();
    }

    static String fields(Dto dto, Object decoded) throws ReflectiveOperationException {
        StringBuilder out = new StringBuilder("ok");
        for (Field field : dto.fields) {
            java.lang.reflect.Field f = decoded.getClass().getDeclaredField(field.property);
            f.setAccessible(true);
            Object value = f.get(decoded);
            out.append(' ').append(field.wire).append('=').append(value == null ? "null" : hex((String) value));
        }
        return out.toString();
    }

    static String rest(Dto dto, String text) {
        try {
            return fields(dto, REST.decodeFromString(dto.serializer, text));
        } catch (SerializationException e) {
            return "refused";
        } catch (Exception e) {
            return "error " + e.getClass().getSimpleName();
        }
    }

    static String mcp(Dto dto, String text) {
        JsonElement tree;
        try {
            tree = REST.parseToJsonElement(text);
        } catch (Exception e) {
            return "unparsed";
        }
        try {
            return fields(dto, REST.decodeFromJsonElement(dto.serializer, tree));
        } catch (SerializationException e) {
            return "refused";
        } catch (Exception e) {
            return "error " + e.getClass().getSimpleName();
        }
    }

    static String wire(String text) {
        String utf8 = new String(text.getBytes(StandardCharsets.UTF_8), StandardCharsets.UTF_8);
        return utf8.replace("\\", "\\\\").replace("\t", "\\t").replace("\n", "\\n").replace("\r", "\\r");
    }

    static String bytesHex(byte[] bytes) {
        StringBuilder out = new StringBuilder();
        for (byte b : bytes) out.append(String.format("%02x", b & 0xff));
        return out.toString();
    }

    static Object read(Object owner, String name) throws ReflectiveOperationException {
        java.lang.reflect.Field f = owner.getClass().getDeclaredField(name);
        f.setAccessible(true);
        return f.get(owner);
    }

    static String value(Object boxed) throws ReflectiveOperationException {
        return boxed == null ? "null" : wire((String) boxed.getClass().getMethod("getValue").invoke(boxed));
    }

    static String propose(String text, Set<Object> roots) {
        ProposeChangeRequest request;
        try {
            request = REST.decodeFromString(ProposeChangeRequest.Companion.serializer(), text);
        } catch (Exception e) {
            return "unparsed";
        }
        try {
            @SuppressWarnings("unchecked")
            ProposeCommandParse parse = ProposeCommandParserKt.parseProposeCommand(request, (Set<RootName>) (Set<?>) roots);
            if (parse instanceof ProposeCommandParse.Invalid invalid) {
                return "invalid " + invalid.getCode() + " " + wire(invalid.getMessage());
            }
            Object command = ((ProposeCommandParse.Ok) parse).getCommand();
            if (command instanceof ProposeCommand.Edit) {
                Object root = read(command, "root");
                return "edit page=" + value(read(command, "pageId")) + " base=" + wire((String) read(command, "baseHash"))
                    + " target=" + value(read(command, "clientTargetPath"))
                    + " content=" + bytesHex((byte[]) read(command, "proposedContent"))
                    + " rationale=" + wire((String) read(command, "rationale"))
                    + " root=" + (root == null ? "null" : wire((String) root));
            }
            return "create root=" + wire((String) read(command, "root")) + " target=" + value(read(command, "targetPath"))
                + " content=" + bytesHex((byte[]) read(command, "proposedContent"))
                + " rationale=" + wire((String) read(command, "rationale"))
                + " page=" + value(read(command, "pageId"));
        } catch (Exception e) {
            return "error " + e.getClass().getSimpleName();
        }
    }

    // ---- propose cases ---------------------------------------------------------------------------------------------

    static final String PAGE = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a";
    static final String HASH = "sha256:" + "a".repeat(64);

    /** Each argument is raw JSON string content, or null to omit the key. */
    static String request(String operation, String root, String pageId, String baseHash, String target, String content,
                          String rationale) {
        List<String[]> members = new ArrayList<>();
        String[][] all = {{"operation", operation}, {"root", root}, {"page_id", pageId}, {"base_hash", baseHash},
            {"target_path", target}, {"proposed_content", content}, {"rationale", rationale}};
        for (String[] pair : all) if (pair[1] != null) members.add(new String[] {key(pair[0]), "\"" + pair[1] + "\""});
        return obj(members);
    }

    static String edit(String root, String pageId, String baseHash, String target, String content, String rationale) {
        return request("edit", root, pageId, baseHash, target, content, rationale);
    }

    static String create(String root, String target, String content, String rationale) {
        return request("create", root, null, null, target, content, rationale);
    }

    static List<String> proposeCases() {
        Set<String> out = new LinkedHashSet<>();
        String[] blanks = {"", " ", "\\t", "\\n", "\\u000b", "\\u000c", "\\r", "\\u001c", "\\u001d", "\\u001e", "\\u001f",
            "\\u0085", "\\u00a0", "\\u1680", "\\u2000", "\\u2007", "\\u200a", "\\u200b", "\\u2028", "\\u2029", "\\u202f",
            "\\u205f", "\\u3000", "\\ufeff", "\\u180e", " \\u001c x"};
        for (String blank : blanks) {
            out.add(edit(null, PAGE, HASH, null, blank, "r"));
            out.add(edit(null, PAGE, HASH, null, "c", blank));
            out.add(edit(null, blank, HASH, null, "c", "r"));
            out.add(edit(null, PAGE, blank, null, "c", "r"));
            out.add(create("docs", blank, "c", "r"));
            out.add(edit(null, PAGE, HASH, blank, "c", "r"));
        }
        for (String operation : new String[] {"edit", "create", "EDIT", "Edit", " edit", "edit\\u0000", "\\uD800", "delete", ""}) {
            out.add(request(operation, "docs", null, null, "a.md", "c", "r"));
        }
        for (String pageId : new String[] {PAGE, PAGE.toUpperCase(), PAGE.replace("-", ""), "{" + PAGE + "}",
            "urn:uuid:" + PAGE, PAGE + " ", "not-a-uuid", "\\uD800", "\\u0661"}) {
            out.add(edit(null, pageId, HASH, null, "c", "r"));
        }
        for (String hash : new String[] {HASH, HASH.toUpperCase(), "sha256:" + "A".repeat(64), "sha256:" + "a".repeat(63),
            "sha256:" + "a".repeat(65), HASH + "\\n", "SHA256:" + "a".repeat(64), "sha256:" + "\\u0661".repeat(64),
            "sha256:\\uD800" + "a".repeat(63), "deadbeef"}) {
            out.add(edit(null, PAGE, hash, null, "c", "r"));
        }
        String[] targets = {"a.md", "notes/new.md", "../x.md", "/x.md", "a//b.md", "a/./b.md", ".", "..", "a/", "x\\u0000y.md",
            "a\\uD800.md", "e\\u0301.md", "e\\uD800\\u0301.md", "\\u00e9.md", "a\\\\b.md", "a\\tb.md", "\\uD83D\\uDE00/x.md"};
        for (String target : targets) {
            out.add(edit(null, PAGE, HASH, target, "c", "r"));
            out.add(create("docs", target, "c", "r"));
        }
        for (String root : new String[] {"docs", "archive", "unregistered", "Not A Root", "", "DOCS", "\\uD800", "a".repeat(32),
            "pb-x", "main", "docs\\u0000"}) {
            out.add(edit(root, PAGE, HASH, null, "c", "r"));
            out.add(create(root, "a.md", "c", "r"));
        }
        out.add(create(null, "a.md", "c", "r"));
        out.add(create(null, null, "c", "r"));
        out.add(request("create", "docs", PAGE, null, "a.md", "c", "r"));
        out.add(request("create", "docs", null, HASH, "a.md", "c", "r"));
        out.add(request("create", "docs", "", "", "a.md", "c", "r"));
        for (String content : new String[] {"\\uD800", "a\\uDC00b", "\\uD83D\\uDE00", "\\uD800\\uD800", "x\\uDBFF",
            "\\uDE00\\uD83D", "\\u0000", "\\r\\n", "\\ufeff#"}) {
            out.add(edit(null, PAGE, HASH, null, content, "r"));
            out.add(create("docs", "a.md", content, "r"));
            out.add(edit(null, PAGE, HASH, null, "c", content));
        }
        return new ArrayList<>(out);
    }

    // ---- main ------------------------------------------------------------------------------------------------------

    static void write(Path path, String header, List<String> rows) throws Exception {
        List<String> lines = new ArrayList<>();
        lines.add("# Generated by RequestDecodingOracle.java; see its header to regenerate.");
        lines.add("# " + header);
        for (String row : rows) {
            if (row.contains("\n") || row.contains("\r")) throw new IllegalStateException("row would not survive TSV: " + row);
            lines.add(row);
        }
        Files.write(path, lines, StandardCharsets.UTF_8);
        System.out.println(path.getFileName() + ": " + rows.size() + " cases");
    }

    public static void main(String[] args) throws Exception {
        Path dir = Path.of(args[0]);
        List<String> rest = new ArrayList<>();
        List<String> mcp = new ArrayList<>();
        for (Dto dto : List.of(PROPOSE, CREATE_PAGE)) {
            for (String text : mutations(dto, true)) {
                rest.add(dto.name + "\t" + hex(text) + "\t" + rest(dto, text));
                mcp.add(dto.name + "\t" + hex(text) + "\t" + mcp(dto, text));
            }
        }
        for (Dto dto : PINNED) {
            for (String text : mutations(dto, false)) rest.add(dto.name + "\t" + hex(text) + "\t" + rest(dto, text));
        }
        write(dir.resolve("rest.tsv"), "dto\tinput\toutcome", rest);
        write(dir.resolve("mcp.tsv"), "dto\tinput\toutcome", mcp);

        java.lang.reflect.Method box = RootName.class.getMethod("box-impl", String.class);
        Set<Object> roots = new LinkedHashSet<>(List.of(box.invoke(null, "docs"), box.invoke(null, "archive")));
        List<String> propose = new ArrayList<>();
        for (String text : proposeCases()) propose.add(hex(text) + "\t" + propose(text, roots));
        write(dir.resolve("propose.tsv"), "input\toutcome", propose);
    }
}
