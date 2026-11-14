import com.vladsch.flexmark.ast.*;
import com.vladsch.flexmark.ext.gfm.strikethrough.StrikethroughExtension;
import com.vladsch.flexmark.ext.gfm.tasklist.TaskListExtension;
import com.vladsch.flexmark.ext.tables.TablesExtension;
import com.vladsch.flexmark.parser.Parser;
import com.vladsch.flexmark.util.ast.*;
import com.vladsch.flexmark.util.data.MutableDataSet;
import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.util.*;

// Regenerate without Gradle, using the cached flexmark 0.64.8 runtime jars:
// task_md_cp=$(rg --files ~/.gradle/caches/modules-2/files-2.1/com.vladsch.flexmark | rg '\.jar$' | paste -sd: -)
// java -da:com.vladsch.flexmark... --class-path "$task_md_cp" RenderOracle.java <this-directory>
// This probes the JVM text visitor and replacement decoder. Heading IDs and resolved URLs use the
// existing server/src/test/resources/golden corpora, which are independent of this parser.
public class RenderOracle {
    static final HexFormat HEX = HexFormat.of();
    static String hex(String s) { return HEX.formatHex(s.getBytes(StandardCharsets.UTF_8)); }
    public static void main(String[] args) throws Exception {
        var dir = Path.of(args[0]);
        var parser = Parser.builder(new MutableDataSet().set(Parser.EXTENSIONS, List.of(
            TablesExtension.create(), StrikethroughExtension.create(), TaskListExtension.create()))).build();
        var out = new StringBuilder("# case\tlink targets hex CSV\tlink text hex CSV (s:hex)\n");
        int count = 0;
        for (String line : Files.readAllLines(dir.resolve("inputs.tsv"))) {
            if (line.isEmpty() || line.startsWith("#")) continue;
            var f = line.split("\t", -1);
            Document doc = parser.parse(new String(HEX.parseHex(f[1]), StandardCharsets.UTF_8));
            var targets = new StringJoiner(",");
            var texts = new StringJoiner(",");
            for (Node node : doc.getDescendants()) {
                String target = null;
                if (node instanceof MailLink mail) target = "mailto:" + mail.getText();
                else if (node instanceof RefNode ref) {
                    if (ref.getReferenceNode(doc) != null) target = ref.getReferenceNode(doc).getUrl().toString();
                } else if (node instanceof Link || node instanceof Image || node instanceof AutoLink) {
                    target = ((LinkNodeBase) node).getUrl().toString();
                }
                if (target != null) {
                    targets.add(hex(target));
                    texts.add("s:" + hex(new TextCollectingVisitor().collectAndGetText(node)));
                }
            }
            out.append(f[0]).append('\t').append(targets).append('\t').append(texts).append('\n');
            count++;
        }
        Files.writeString(dir.resolve("oracle.tsv"), out);
        var bytes = new StringBuilder("# name\tsource hex\tJVM replacement-decoded UTF-8 hex\n");
        int invalid = 0;
        for (String line : Files.readAllLines(dir.resolve("invalid.tsv"))) {
            if (line.isEmpty() || line.startsWith("#")) continue;
            var f = line.split("\t", -1);
            bytes.append(line).append('\t').append(hex(new String(HEX.parseHex(f[1]), StandardCharsets.UTF_8))).append('\n');
            invalid++;
        }
        Files.writeString(dir.resolve("invalid-oracle.tsv"), bytes);
        System.out.println("Wrote " + count + " visitor cases and " + invalid + " replacement-decoder cases");
    }
}
