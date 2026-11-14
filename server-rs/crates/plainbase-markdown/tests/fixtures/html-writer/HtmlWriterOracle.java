import com.plainbase.frameworks.markdown.FlexmarkRenderer;
import com.plainbase.domain.content.TreePath;
import com.plainbase.domain.page.PageIndexView;
import com.plainbase.domain.model.LinkOutcome;
import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.util.*;

// Regenerate with compiled server classes from the matching Kotlin source and Gradle-cache runtime jars:
// task_md_cp="<server/build/classes/kotlin/main>:$(rg --files ~/.gradle/caches/modules-2/files-2.1 | rg '/(com.vladsch.flexmark|org.jetbrains.kotlin/kotlin-stdlib|org.jetbrains/annotations)/.*\.jar$' | paste -sd: -)"
// java -da:com.vladsch.flexmark... --class-path "$task_md_cp" HtmlWriterOracle.java <this-directory>
// Expected HTML and resolution values come from the real JVM page and fragment renderer, never a second writer.
public class HtmlWriterOracle {
    static final HexFormat HEX = HexFormat.of();
    static String hex(String s) { return HEX.formatHex(s.getBytes(StandardCharsets.UTF_8)); }
    public static void main(String[] args) throws Exception {
        var dir = Path.of(args[0]);
        var index = new PageIndexView() {
            public EntryKind kindOf(TreePath path) { return null; }
            public String pageUrl(TreePath path) { return null; }
            public String assetUrl(TreePath path) { return null; }
        };
        var renderer = new FlexmarkRenderer(index);
        var path = TreePath.Companion.require("callouts/tasks.md");
        var out = new StringBuilder("# name\tMarkdown hex\tpage HTML hex\tfragment HTML hex\theading IDs hex CSV\tlink outcome CSV (r:URL hex or b:reason)\tlink targets hex CSV\tsection text CSV (s:hex)\n");
        int count = 0;
        for (String line : Files.readAllLines(dir.resolve("inputs.tsv"))) {
            if (line.isEmpty() || line.startsWith("#")) continue;
            var f = line.split("\t", -1);
            var source = HEX.parseHex(f[1]);
            var page = renderer.render(path, source);
            var headings = new StringJoiner(",");
            for (var h : page.getHeadings()) headings.add(hex(h.getId()));
            var outcomes = new StringJoiner(",");
            var targets = new StringJoiner(",");
            var sections = new StringJoiner(",");
            for (var section : page.getSections()) sections.add("s:" + hex(section.getText()));
            for (var link : page.getLinks()) {
                targets.add(hex(link.getTarget()));
                var outcome = link.getOutcome();
                if (outcome instanceof LinkOutcome.Resolved r) outcomes.add("r:" + hex(r.getUrl()));
                else if (outcome instanceof LinkOutcome.Broken b) outcomes.add("b:" + b.getReason().getWireValue());
            }
            out.append(line).append('\t').append(hex(page.getHtml())).append('\t')
                .append(hex(renderer.renderFragment(path, new String(source, StandardCharsets.UTF_8))))
                .append('\t').append(headings).append('\t').append(outcomes).append('\t').append(targets)
                .append('\t').append(sections).append('\n');
            count++;
        }
        Files.writeString(dir.resolve("oracle.tsv"), out);
        System.out.println("Wrote " + count + " JVM HTML cases");
    }
}
