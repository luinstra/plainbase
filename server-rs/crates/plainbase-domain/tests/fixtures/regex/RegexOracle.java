import java.lang.reflect.Field;
import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.util.*;
import java.util.regex.*;

public class RegexOracle {
    record Spec(String file, String owner, String field, boolean find, List<String> seeds) {}
    static String hex(String text) {
        return HexFormat.of().formatHex(text.getBytes(StandardCharsets.UTF_8));
    }
    public static void main(String[] args) throws Exception {
        String domain = "com.plainbase.domain.";
        String uuid = "0190aaaa-0000-4000-8000-000000000003";
        var specs = List.of(
            new Spec("tinted", "theming.TintedSchemes", "topEntry", true, List.of("a:", "name: value", "a-_9: x", "a".repeat(1023)+":", "a".repeat(1024)+":", "a".repeat(1025)+":")),
            new Spec("tinted", "theming.TintedSchemes", "paletteEntry", true, List.of("  base00:", "  _-9: x", "  a".repeat(2)+":", "  "+"a".repeat(1025)+":")),
            new Spec("tinted", "theming.TintedSchemes", "quoted", false, List.of("\"\"", "\"abc\"", "\"a\\b\"", "\"😀\" \t#comment", "\"abc\"#x", "\"abc\" \t")),
            new Spec("tinted", "theming.TintedSchemes", "trail", false, List.of("", " ", "\t", "#x", " \t#comment")),
            new Spec("tinted", "theming.TintedSchemes", "empty", false, List.of("", " \t", "#x", " \t#comment")),
            new Spec("tinted", "theming.TintedSchemes", "canonicalHex", false, List.of("#abcdef", "#ABCDEF", "#123456", "#abc", "abcdef")),
            new Spec("tinted", "theming.TintedSchemes", "builderHex", false, List.of("abc", "ABCDEF", "123456", "#abc", "#abcdef")),
            new Spec("discussion", "discussion.DiscussionCodecKt", "pageIdPeekPattern", false, List.of("page_id: \""+uuid+"\"", "page_id: \""+uuid.toUpperCase(Locale.ROOT)+"\"")),
            new Spec("discussion", "discussion.DiscussionCodec", "timePattern", false, List.of("2026-09-23T10:00:00.000Z", "9999-99-99T99:99:99.999Z", "0000-00-00T00:00:00.000Z")),
            new Spec("discussion", "discussion.DiscussionCodec", "integerPattern", false, List.of("0", "1", "1234567890", "12345678901", "01", "+1", "-1")),
            new Spec("discussion", "discussion.DiscussionCodec", "headPattern", true, List.of("format: x", "a_:", "A:", "a1:", "_:", "key:")),
            new Spec("discussion", "discussion.DiscussionCodec", "headingPattern", false, List.of("1 ", "6 text", "0 bad", "7 bad", "2 😀", "3 a\nb")),
            new Spec("discussion", "discussion.DiscussionCodec", "commentHashPattern", false, List.of("a".repeat(40), "f".repeat(64), "0".repeat(40), "A".repeat(64))),
            new Spec("discussion", "discussion.DiscussionCodec", "sha256Pattern", false, List.of("sha256:"+"a".repeat(64), "sha256:"+"0".repeat(64))),
            new Spec("frontmatter", "service.FrontmatterPatcher", "ID_KEY_LINE", false, List.of("id:", "id:value", "id: value", "id \t: x", " id: x")),
            new Spec("frontmatter", "service.FrontmatterPatcher", "ID_VALUE_LINE", false, List.of("id:", "id:value", "id: value", "id \t:\tx", " id: x"))
        );
        var output = new LinkedHashMap<String, StringBuilder>();
        var alphabet = new ArrayList<String>();
        for (int c=0; c<128; c++) alphabet.add(Character.toString(c));
        alphabet.addAll(List.of("\u0085", "\u00a0", "\u2028", "\u2029", "\u001c", "é", "😀", "١", "１", "𝟙"));
        String[] endings = {"", " ", "\t", "\n", "\r", "\r\n", "\u0085", "\u2028", "\u2029", "\n\n", "\r\n\r\n", "x"};
        var random = new Random(0x5265676578L);
        for (var spec : specs) {
            Field field = Class.forName(domain+spec.owner).getDeclaredField(spec.field);
            field.setAccessible(true);
            Object regex = field.get(null);
            Pattern pattern = (Pattern)regex.getClass().getMethod("toPattern").invoke(regex);
            var inputs = new LinkedHashSet<String>();
            inputs.addAll(List.of("", "\n", "\r\n", "😀"));
            for (String seed : spec.seeds) {
                for (String end : endings) {
                    inputs.add(seed+end);
                    inputs.add(end+seed);
                }
                // Insert every ASCII character and the Unicode hazards at each seed's edges and middle.
                for (String c : alphabet) {
                    for (int point : new int[]{0, seed.length()/2, seed.length()}) {
                        // Keep only scalar-value input strings, as Rust str cannot hold lone surrogates.
                        if (point>0 && point<seed.length() && Character.isHighSurrogate(seed.charAt(point-1))) continue;
                        inputs.add(seed.substring(0, point)+c+seed.substring(point));
                    }
                }
            }
            for (int n=0; n<300; n++) {
                var text = new StringBuilder();
                int length = random.nextInt(25);
                for (int j=0; j<length; j++) text.append(alphabet.get(random.nextInt(alphabet.size())));
                inputs.add(text.toString());
            }
            var rows = output.computeIfAbsent(spec.file, key -> new StringBuilder());
            for (String text : inputs) {
                Matcher matcher = pattern.matcher(text);
                boolean accepted = spec.find ? matcher.find() : matcher.matches();
                rows.append(spec.field).append('\t').append(hex(text)).append('\t').append(accepted ? '1' : '0');
                if (accepted) {
                    for (int group=1; group<=matcher.groupCount(); group++) {
                        String capture = matcher.group(group);
                        rows.append('\t').append(capture == null ? "-" : hex(capture));
                    }
                }
                rows.append('\n');
            }
            System.out.println(spec.field+" flags="+pattern.flags()+" pattern="+pattern+" cases="+inputs.size());
        }
        for (var entry : output.entrySet()) {
            Files.writeString(Path.of(entry.getKey()+"-regex.tsv"), entry.getValue(), StandardCharsets.UTF_8);
        }
    }
}
