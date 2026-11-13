import com.vladsch.flexmark.ast.*;
import com.vladsch.flexmark.ext.gfm.strikethrough.StrikethroughExtension;
import com.vladsch.flexmark.ext.gfm.tasklist.TaskListExtension;
import com.vladsch.flexmark.ext.tables.*;
import com.vladsch.flexmark.parser.Parser;
import com.vladsch.flexmark.util.ast.*;
import com.vladsch.flexmark.util.data.MutableDataSet;
import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.util.*;

// Regenerate with flexmark 0.64.8 and its runtime jars on the classpath:
// java -da:com.vladsch.flexmark... --class-path '<runtime-lib>/*' SourceTreeOracle.java <this-directory>
// inputs-*.tsv retain deduplicated bodies from the original JVM comparison corpus.
// excluded.tsv identifies the original text defects and approved dialect differences.
// Callout rewriting is deliberately absent: this dump measures the parser before that transformation.
public class SourceTreeOracle {
    static final HexFormat HEX = HexFormat.of();
    static String hex(String s) { return HEX.formatHex(s.getBytes(StandardCharsets.UTF_8)); }
    static String text(Node n) { return new TextCollectingVisitor().collectAndGetText(n); }
    static int byteAt(String body, int at) { return body.substring(0, at).getBytes(StandardCharsets.UTF_8).length; }

    static String kind(Node n) {
        if (n instanceof Heading) return "Heading";
        if (n instanceof Paragraph) return n.getParent() instanceof ListItem ? null : "Paragraph";
        if (n instanceof BlockQuote) return "Blockquote";
        if (n instanceof BulletList || n instanceof OrderedList) return "List";
        if (n instanceof ListItem) return "ListItem";
        if (n instanceof FencedCodeBlock || n instanceof IndentedCodeBlock) return "Code";
        if (n instanceof TableBlock) return "Table";
        if (n instanceof ThematicBreak) return "ThematicBreak";
        if (n instanceof HtmlBlock || n instanceof HtmlCommentBlock) return "HtmlBlock";
        return null;
    }

    static boolean whitespace(char c) { return Character.isWhitespace(c) || Character.isSpaceChar(c); }
    static class Sections {
        final IdentityHashMap<Node, Integer> headings;
        final StringBuilder out;
        final ArrayList<String> chunks = new ArrayList<>();
        Integer open;
        Sections(IdentityHashMap<Node, Integer> headings, StringBuilder out) { this.headings = headings; this.out = out; }
        void close() {
            String s = String.join("\n", chunks);
            if (open != null || !s.isEmpty()) out.append("S\t").append(open == null ? "-" : open).append('\t').append(hex(s)).append('\n');
            chunks.clear();
        }
        void descend(Node parent) {
            for (Node child : parent.getChildren()) {
                if (child instanceof Heading) { close(); open = headings.get(child); }
                else {
                    boolean nested = false;
                    for (Node n : child.getDescendants()) if (n instanceof Heading) { nested = true; break; }
                    if (nested) descend(child);
                    else {
                        String s = text(child);
                        int end = s.length();
                        while (end > 0 && whitespace(s.charAt(end - 1))) end--;
                        if (end > 0) chunks.add(s.substring(0, end));
                    }
                }
            }
        }
    }

    static String snapshot(Parser parser, String body) {
        Document doc = parser.parse(body);
        var out = new StringBuilder();
        var headings = new IdentityHashMap<Node, Integer>();
        for (Node n : doc.getDescendants()) {
            String kind = kind(n);
            int start = n.getStartOffset();
            if (n instanceof IndentedCodeBlock) {
                while (start > 0 && body.charAt(start - 1) != '\n' && body.charAt(start - 1) != '\r') start--;
                if (!(n.getParent() instanceof Document)) start = Math.max(start, n.getParent().getStartOffset());
            }
            if (kind != null && n.getEndOffset() > start) out.append("B\t").append(kind).append('\t')
                .append(byteAt(body, start)).append('\t').append(byteAt(body, n.getEndOffset())).append('\n');
            if (n instanceof Heading h) {
                headings.put(n, headings.size());
                out.append("H\t").append(h.getLevel()).append('\t').append(byteAt(body, start)).append('\t')
                    .append(byteAt(body, n.getEndOffset())).append('\t').append(hex(text(n))).append('\n');
            }
            String target = null;
            if (n instanceof MailLink mail) target = "mailto:" + mail.getText();
            else if (n instanceof RefNode ref) {
                if (ref.getReferenceNode(doc) != null) target = ref.getReferenceNode(doc).getUrl().toString();
            } else if ((n instanceof Link || n instanceof Image || n instanceof AutoLink) && n instanceof LinkNodeBase link) target = link.getUrl().toString();
            if (target != null) out.append("L\t").append(n instanceof Image || n instanceof ImageRef).append('\t')
                .append(byteAt(body, n.getStartOffset())).append('\t').append(byteAt(body, n.getEndOffset())).append('\t')
                .append(hex(target)).append('\t').append(hex(text(n))).append('\n');
        }
        var sections = new Sections(headings, out);
        sections.descend(doc); sections.close();
        return out.toString();
    }

    public static void main(String[] args) throws Exception {
        ClassLoader.getSystemClassLoader().setPackageAssertionStatus("com.vladsch.flexmark", false);
        var options = new MutableDataSet().set(Parser.EXTENSIONS, List.of(
            TablesExtension.create(), StrikethroughExtension.create(), TaskListExtension.create()));
        var parser = Parser.builder(options).build();
        int count = 0;
        try (var paths = Files.list(Path.of(args[0]))) {
            for (Path input : paths.filter(p -> p.getFileName().toString().startsWith("inputs-") || p.getFileName().toString().equals("span-inputs.tsv")).sorted().toList()) {
                boolean spansOnly = input.getFileName().toString().equals("span-inputs.tsv");
                var output = new StringBuilder("# flexmark 0.64.8, assertions disabled\n");
                for (String line : Files.readAllLines(input)) {
                    if (line.isEmpty() || line.startsWith("#")) continue;
                    var fields = line.split("\t", -1);
                    var body = new String(HEX.parseHex(fields[1]), StandardCharsets.UTF_8);
                    String expected = snapshot(parser, body);
                    if (spansOnly) expected = expected.lines().filter(l -> l.startsWith("B\t")).reduce("", (a, b) -> a + b + "\n");
                    output.append(line).append('\t').append(hex(expected)).append('\n');
                    count++;
                }
                String name = spansOnly ? "span-oracle.tsv" : input.getFileName().toString().replace("inputs-", "oracle-");
                Files.writeString(input.resolveSibling(name), output);
            }
        }
        System.out.println("Wrote " + count + " flexmark cases");
    }
}
