// Regenerate from this directory: java Oracle.java > lexical.tsv
// Uses the JVM path and UTF-16 letter primitives of the mirror containment predicate.
import java.nio.file.Path;

class Oracle {
    static boolean escapes(String raw, Path root) {
        if (raw.indexOf('\\') >= 0) return true;
        for (String segment : raw.split("/", -1)) {
            if (segment.length() >= 2 && segment.charAt(1) == ':' && Character.isLetter(segment.charAt(0))) return true;
        }
        return !root.resolve(raw).normalize().startsWith(root);
    }

    static String hex(String s) {
        return s.isEmpty() ? "-" : java.util.HexFormat.of().formatHex(s.getBytes(java.nio.charset.StandardCharsets.UTF_8));
    }

    public static void main(String[] args) {
        String[][] cases = {
            {"/mirror", "a/../b.md"}, {"/mirror", "../mirror/b.md"},
            {"/mirror", "../../b.md"}, {"/mirror", "/mirror/a.md"},
            {"/mirror", "/elsewhere/a.md"}, {"/mirror", "a//b.md"},
            {"/mirror", ""}, {"/mirror", "a/."}, {"/mirror", "nul\0.md"},
            {"/mirror", "C:evil"}, {"/mirror", "sub/é:evil"},
            {"/mirror", "ǅ:evil"}, {"/mirror", "ʰ:evil"}, {"/mirror", "中:evil"},
            {"/mirror", "Ⅰ:ok"}, {"/mirror", "1:ok"}, {"/mirror", "𝒜:ok"},
            {"/mirror", "a\u001c.md"}, {"/mirror", "sub\\evil"},
            {"mirror", "a/../b"}, {"../mirror", "a/../b"},
            {".", "a"}, {"", "a"}, {"", ""}, {"/mirror/.", "a"},
            {"/mirror/../mirror", "a"}, {"/", "../../a"}, {"/mirror", "a/../../mirror/b"},
            {"/mirror", "\\\0"}, {"/mirror", "C:\0"}
        };
        System.out.println("# root-utf8-hex\traw-utf8-hex\tescape-or-error");
        for (String[] c : cases) {
            String result;
            try { result = Boolean.toString(escapes(c[1], Path.of(c[0]))); }
            catch (java.nio.file.InvalidPathException error) { result = "error"; }
            System.out.println(hex(c[0]) + "\t" + hex(c[1]) + "\t" + result);
        }
    }
}
