import java.nio.charset.StandardCharsets;
import java.util.Base64;
import java.util.regex.Pattern;

// Regenerate from the repository root with:
// java server-rs/crates/plainbase-store/tests/fixtures/discussion-rows/MatchOracle.java > server-rs/crates/plainbase-store/tests/fixtures/discussion-rows/matches.tsv
// Uses the JVM server's cache patterns and numeric parsing, including signed-long line placement.
class MatchOracle {
    static final Pattern RANGE = Pattern.compile("^(exact|moved):([0-9]+)-([0-9]+)$");
    static final Pattern PAIR = Pattern.compile("^([0-9]+)-([0-9]+)$");
    static final Pattern AMBIGUOUS = Pattern.compile("^ambiguous:([0-9]+):([tf]):(.+)$");

    static String range(String text) {
        var m = PAIR.matcher(text);
        if (!m.matches()) return null;
        try {
            int a = Integer.parseInt(m.group(1));
            int b = Integer.parseInt(m.group(2));
            return a <= b ? a + "-" + b : null;
        } catch (NumberFormatException e) { return null; }
    }
    static String decode(String raw, String placement) {
        if (raw.equals("page_level")) return "page_level";
        if (raw.equals("changed")) {
            if (placement == null) return null;
            if (placement.startsWith("heading:")) return "changed|" + placement;
            if (!placement.startsWith("line:")) return null;
            try {
                long n = Long.parseLong(placement.substring(5));
                return n > 0 ? "changed|line:" + n : null;
            } catch (NumberFormatException e) { return null; }
        }
        var r = RANGE.matcher(raw);
        if (r.matches()) {
            String parsed = range(r.group(2) + "-" + r.group(3));
            return parsed == null ? null : r.group(1) + ":" + parsed;
        }
        var a = AMBIGUOUS.matcher(raw);
        if (!a.matches()) return null;
        try {
            int count = Integer.parseInt(a.group(1));
            if (count <= 0) return null;
            String[] pieces = a.group(3).split(",", -1);
            if (pieces.length > 20) return null;
            var ranges = new String[pieces.length];
            for (int i = 0; i < pieces.length; i++) {
                ranges[i] = range(pieces[i]);
                if (ranges[i] == null) return null;
            }
            return "ambiguous:" + count + ":" + a.group(2) + ":" + String.join(",", ranges);
        } catch (NumberFormatException e) { return null; }
    }
    static String field(String s) {
        return s == null ? "-" : Base64.getEncoder().encodeToString(s.getBytes(StandardCharsets.UTF_8));
    }
    public static void main(String[] args) {
        String[][] cases = {
            {"page_level", null}, {"page_level\n", null}, {"unknown", null}, {"", null},
            {"changed", null}, {"changed", "heading:"}, {"changed", "heading:😀\n雪"},
            {"changed", "line:1"}, {"changed", "line:+2"}, {"changed", "line:٠٣"},
            {"changed", "line:9223372036854775807"}, {"changed", "line:9223372036854775808"},
            {"changed", "line:0"}, {"changed", "line:-1"}, {"changed", "line: 1"},
            {"changed", "line:1\n"}, {"changed", "LINE:1"}, {"changed", "line:𝟙"},
            {"exact:0-0", null}, {"exact:0004-0008", null}, {"moved:8-8", null},
            {"exact:2147483647-2147483647", null}, {"exact:2147483648-2147483648", null},
            {"exact:8-4", null}, {"moved:8-4", null}, {"exact:+1-2", null},
            {"exact:١-٢", null}, {"exact:-1-2", null}, {"exact:1-2\n", null},
            {" exact:1-2", null}, {"exact:1-2-3", null}, {"exact:1-", null},
            {"ambiguous:2:f:4-8,8-8", null}, {"ambiguous:0002:t:01-02", null},
            {"ambiguous:2147483647:f:0-1", null}, {"ambiguous:2147483648:f:0-1", null},
            {"ambiguous:0:f:0-1", null}, {"ambiguous:+1:f:0-1", null},
            {"ambiguous:١:f:0-1", null}, {"ambiguous:1:x:0-1", null},
            {"ambiguous:1:f:", null}, {"ambiguous:2:f:4-8,9-8", null},
            {"ambiguous:1:f:0-1,", null}, {"ambiguous:1:f:,0-1", null},
            {"ambiguous:1:f:0-1\u0085", null}, {"ambiguous:1:f:0-1\u2028", null},
            {"ambiguous:1:f:0-1\r", null}, {"ambiguous:1:f:0-1\n", null},
            {"ambiguous:21:t:" + "0-1,".repeat(19) + "0-1", null},
            {"ambiguous:21:t:" + "0-1,".repeat(20) + "0-1", null}
        };
        for (var c : cases) {
            System.out.println(field(c[0]) + "\t" + field(c[1]) + "\t" + field(decode(c[0], c[1])));
        }
    }
}
