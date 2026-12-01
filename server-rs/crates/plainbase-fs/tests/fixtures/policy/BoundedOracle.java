// Regenerate from this directory: java BoundedOracle.java bounded-input.tsv > bounded.tsv
// File results come from the JDK; traversal expectations are the original policy test's assertions.
import java.nio.file.FileSystems;
import java.nio.file.Files;
import java.nio.file.Path;

class BoundedOracle {
    public static void main(String[] args) throws Exception {
        System.out.println("# pattern\taction\tpath\texpected");
        for (String line : Files.readAllLines(Path.of(args[0]))) {
            if (line.startsWith("#") || line.isEmpty()) continue;
            String[] fields = line.split("\t");
            String expected = fields[1].equals("file")
                ? Boolean.toString(FileSystems.getDefault().getPathMatcher("glob:" + fields[0]).matches(Path.of(fields[2])))
                : fields[3];
            System.out.println(fields[0] + "\t" + fields[1] + "\t" + fields[2] + "\t" + expected);
        }
    }
}
