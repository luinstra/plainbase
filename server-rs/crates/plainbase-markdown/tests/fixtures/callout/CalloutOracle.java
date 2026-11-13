import com.plainbase.frameworks.markdown.CalloutAdapter;
import com.plainbase.frameworks.markdown.CalloutMetadata;
import com.vladsch.flexmark.ast.BlockQuote;
import com.vladsch.flexmark.ext.gfm.strikethrough.StrikethroughExtension;
import com.vladsch.flexmark.ext.gfm.tasklist.TaskListExtension;
import com.vladsch.flexmark.ext.tables.TablesExtension;
import com.vladsch.flexmark.parser.Parser;
import com.vladsch.flexmark.util.ast.TextCollectingVisitor;
import com.vladsch.flexmark.util.data.MutableDataSet;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.HexFormat;
import java.util.List;
import java.util.StringJoiner;

// Regenerate using compiled server classes and flexmark 0.64.8 runtime jars:
// java -da:com.vladsch.flexmark... --class-path '<server-runtime-lib>/*' CalloutOracle.java <this-directory>
// inputs.tsv contains UTF-8 hex bodies; oracle.tsv freezes the real adapter's types and collected text.
public class CalloutOracle {
    public static void main(String[] args) throws Exception {
        var dir = Path.of(args[0]);
        var hex = HexFormat.of();
        var options = new MutableDataSet().set(Parser.EXTENSIONS, List.of(
            TablesExtension.create(), StrikethroughExtension.create(), TaskListExtension.create()));
        var parser = Parser.builder(options).build();
        var output = new StringBuilder("# name\tinput UTF-8 hex\tquote byte start:type pairs\tcollected text UTF-8 hex\n");
        for (var row : Files.readAllLines(dir.resolve("inputs.tsv"))) {
            if (row.startsWith("#") || row.isEmpty()) continue;
            var fields = row.split("\t", -1);
            var body = new String(hex.parseHex(fields[1]), StandardCharsets.UTF_8);
            var doc = parser.parse(body);
            CalloutMetadata metadata = CalloutAdapter.INSTANCE.apply(doc);
            var types = new StringJoiner(",");
            for (var node : doc.getDescendants()) {
                if (node instanceof BlockQuote quote) {
                    var type = metadata.typeOf(quote);
                    if (type != null) {
                        int start = body.substring(0, quote.getStartOffset()).getBytes(StandardCharsets.UTF_8).length;
                        types.add(start + ":" + type.getWireValue());
                    }
                }
            }
            var text = new TextCollectingVisitor().collectAndGetText(doc);
            output.append(fields[0]).append('\t').append(fields[1]).append('\t').append(types)
                .append('\t').append(hex.formatHex(text.getBytes(StandardCharsets.UTF_8))).append('\n');
        }
        Files.writeString(dir.resolve("oracle.tsv"), output);
    }
}
