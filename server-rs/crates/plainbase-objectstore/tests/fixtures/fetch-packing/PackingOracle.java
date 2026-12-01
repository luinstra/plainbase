import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;
import java.util.Map;
import java.util.stream.Collectors;

// The input columns come from ObjectContentStorePackingTest. The no_lost_entries
// lengths (3,1,1,3) come from the Kotlin packing rule. The test checks flattened order.
// Regenerate the output column with the compiled Kotlin server and its runtime
// dependencies on the classpath.
// java -cp "${KOTLIN_SERVER_CLASSPATH}" PackingOracle.java cases.tsv > regenerated.tsv
public class PackingOracle {
    public static void main(String[] args) throws Exception {
        var objectstore = "com.plainbase.frameworks.objectstore.";
        var store = Class.forName(objectstore + "ObjectContentStore");
        var companion = store.getField("Companion").get(null);
        var pack = Arrays.stream(companion.getClass().getDeclaredMethods())
            .filter(method -> method.getName().startsWith("packForFetch")
                && method.getParameterCount() == 3)
            .findFirst().orElseThrow();
        var constructor = Class.forName(objectstore + "MirrorListedEntry")
            .getDeclaredConstructor(String.class, String.class, Long.class);
        for (var row : Files.readAllLines(Path.of(args[0]))) {
            var fields = row.split("\t", -1);
            var entries = new ArrayList<Map.Entry<String, Object>>();
            var sizes = fields[3].startsWith("?*")
                ? "?,".repeat(Integer.parseInt(fields[3].substring(2))).split(",")
                : fields[3].equals("-") ? new String[0] : fields[3].split(",");
            for (int i = 0; i < sizes.length; i++) {
                var size = sizes[i].equals("?") ? null : Long.valueOf(sizes[i]);
                var key = "k" + i;
                entries.add(Map.entry(key, constructor.newInstance(key + ".md", "\"e" + i + "\"", size)));
            }
            var chunks = (List<?>) pack.invoke(companion, entries,
                Long.parseLong(fields[1]), Integer.parseInt(fields[2]));
            var flattened = chunks.stream().flatMap(chunk -> ((List<?>) chunk).stream()).toList();
            if (!flattened.equals(entries)) {
                throw new AssertionError("packing changed the worklist for " + fields[0]);
            }
            var lengths = chunks.stream().map(chunk -> String.valueOf(((List<?>) chunk).size()))
                .collect(Collectors.joining(","));
            System.out.println(String.join("\t", fields[0], fields[1], fields[2], fields[3],
                lengths.isEmpty() ? "-" : lengths));
        }
    }
}
