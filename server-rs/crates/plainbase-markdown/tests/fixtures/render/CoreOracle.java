import com.plainbase.frameworks.markdown.CalloutAdapter;
import com.plainbase.frameworks.markdown.CalloutNodeRenderer;
import com.vladsch.flexmark.ext.gfm.strikethrough.StrikethroughExtension;
import com.vladsch.flexmark.ext.gfm.tasklist.TaskListExtension;
import com.vladsch.flexmark.ext.tables.TablesExtension;
import com.vladsch.flexmark.html.HtmlRenderer;
import com.vladsch.flexmark.parser.Parser;
import com.vladsch.flexmark.util.data.MutableDataSet;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.HexFormat;
import java.util.List;

// java -cp '<server/build/install/plainbase/lib/*>' CoreOracle.java ranges-inputs.tsv core-oracle.tsv
// Matches SourceRangesTest.renderWithCore, including the callout renderer.
public class CoreOracle {
    public static void main(String[] args) throws Exception {
        var hex = HexFormat.of();
        var options = new MutableDataSet()
            .set(Parser.EXTENSIONS, List.of(TablesExtension.create(), StrikethroughExtension.create(), TaskListExtension.create()))
            .set(HtmlRenderer.ESCAPE_HTML, true)
            .set(HtmlRenderer.GENERATE_HEADER_ID, true)
            .set(HtmlRenderer.RENDER_HEADER_ID, true).toImmutable();
        var parser = Parser.builder(options).build();
        var out = new StringBuilder("# name\tcore HTML hex\n");
        for (var line : Files.readAllLines(Path.of(args[0]))) {
            if (!line.startsWith("html-block-")) continue;
            var fields = line.split("\t", -1);
            var document = parser.parse(new String(hex.parseHex(fields[2]), StandardCharsets.UTF_8));
            var callouts = CalloutAdapter.INSTANCE.apply(document);
            var html = HtmlRenderer.builder(options)
                .nodeRendererFactory(new CalloutNodeRenderer.Factory(callouts)).build().render(document);
            out.append(fields[0]).append('\t').append(hex.formatHex(html.getBytes(StandardCharsets.UTF_8))).append('\n');
        }
        Files.writeString(Path.of(args[1]), out);
        System.out.println("rendered 6 core HTML cases");
    }
}
