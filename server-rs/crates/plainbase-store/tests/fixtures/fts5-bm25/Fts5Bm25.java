// Regenerate with the compiled JVM server distribution (sqlite-jdbc 3.53.4.0):
// java -cp '<server install lib>/*' Fts5Bm25.java <this directory>
// Uses the production provider and writes scores.tsv with raw IEEE-754 bits, never rounded decimal scores.
// The documents and reflection bridge are reduced from the provider differential corpus.
import com.plainbase.domain.content.TreePath;
import com.plainbase.domain.page.PageId;
import com.plainbase.domain.root.RootName;
import com.plainbase.domain.search.PageDocuments;
import com.plainbase.domain.search.SearchQuery;
import com.plainbase.domain.search.SectionDocument;
import com.plainbase.frameworks.search.Fts5SearchProvider;
import com.plainbase.frameworks.search.SearchDb;
import java.lang.reflect.Constructor;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.Comparator;
import java.util.List;

public class Fts5Bm25 {
    static Constructor<?> constructor(Class<?> type, int count) {
        for (var c : type.getDeclaredConstructors()) {
            var p = c.getParameterTypes();
            if (p.length == count && p[count - 1].getName().endsWith("DefaultConstructorMarker")) {
                c.setAccessible(true);
                return c;
            }
        }
        throw new IllegalStateException(type.getName());
    }

    static List<String> list(String field) {
        return field.equals("-") ? List.of() : List.of(field.split("\\|", -1));
    }

    static PageDocuments page(String[] f, List<SectionDocument> sections) throws Exception {
        var id = PageId.Companion.require(String.format("0197aaaa-0000-7000-8000-%012x", Integer.parseInt(f[1])));
        var root = RootName.Companion.getClass().getMethod("require-Lwa23NU", String.class).invoke(RootName.Companion, f[2]);
        return (PageDocuments) constructor(PageDocuments.class, 6).newInstance(id, f[5], root, TreePath.Companion.require(f[3]), sections, null);
    }

    public static void main(String[] args) throws Exception {
        var dir = Path.of(args[0]);
        var pages = new ArrayList<PageDocuments>();
        String[] current = null;
        var sections = new ArrayList<SectionDocument>();
        for (var line : Files.readAllLines(dir.resolve("corpus.txt"))) {
            if (line.isEmpty() || line.startsWith("#")) continue;
            var f = line.split("¦", -1);
            if (f[0].equals("PAGE")) {
                if (current != null) pages.add(page(current, sections));
                current = f;
                sections = new ArrayList<>();
            } else {
                var id = PageId.Companion.require(String.format("0197aaaa-0000-7000-8000-%012x", Integer.parseInt(current[1])));
                String heading = f[1].equals("-") ? null : f[1];
                sections.add(new SectionDocument(id, heading, current[4], heading,
                    heading == null ? List.of() : List.of(current[4], heading), f[2], list(current[7]),
                    current[9].equals("-") ? null : current[9], list(current[8]), TreePath.Companion.require(current[3]), current[6]));
            }
        }
        if (current != null) pages.add(page(current, sections));
        var tmp = Files.createTempDirectory("fts5-bm25-jvm");
        try {
            var out = new StringBuilder("# query\tpage id\theading (- null)\tscore bits (hex)\n");
            try (var db = new SearchDb(tmp.resolve("search.db"))) {
                var provider = new Fts5SearchProvider(db);
                provider.rebuild(kotlin.collections.CollectionsKt.asSequence(pages), null);
                for (var text : Files.readAllLines(dir.resolve("queries.txt"))) {
                    var query = (SearchQuery) constructor(SearchQuery.class, 6).newInstance(text, 20, 0, null, null, null);
                    for (var hit : provider.search(query).getHits()) {
                        out.append(text).append('\t').append(hit.getPageId().getValue()).append('\t')
                            .append(hit.getHeadingId() == null ? "-" : hit.getHeadingId()).append('\t')
                            .append(Long.toHexString(Double.doubleToRawLongBits(hit.getScore()))).append('\n');
                    }
                }
            }
            Files.writeString(dir.resolve("scores.tsv"), out);
        } finally {
            try (var paths = Files.walk(tmp)) {
                for (var path : paths.sorted(Comparator.reverseOrder()).toList()) Files.deleteIfExists(path);
            }
        }
    }
}
