import java.lang.reflect.Method;
import java.nio.file.FileSystems;
import java.nio.file.InvalidPathException;
import java.nio.file.Path;
import java.nio.file.Files;
import java.nio.charset.StandardCharsets;
import java.text.Normalizer;
import java.util.HexFormat;
import java.util.regex.Pattern;
import java.util.regex.PatternSyntaxException;

/**
 * Regenerate from this directory with JDK 25 on macOS:
 * java --add-opens java.base/sun.nio.fs=ALL-UNNAMED GlobOracle.java cases.tsv > oracle.tsv
 * The default matcher is the exact JDK call in IgnoreRules. Compiling the Unix translation
 * without CANON_EQ also records Linux semantics on macOS, without a Linux host.
 * Hex UTF-8 fields keep tabs, line terminators and normalization forms byte-exact; '-' is empty.
 */
class GlobOracle {
    private static final HexFormat HEX = HexFormat.of();

    private static String decode(String text) {
        return text.equals("-") ? "" : new String(HEX.parseHex(text), StandardCharsets.UTF_8);
    }

    private static String outcome(String glob, String path, Method unix, boolean linux) throws Exception {
        try {
            if (linux) {
                glob = Normalizer.normalize(glob, Normalizer.Form.NFC);
                path = Normalizer.normalize(path, Normalizer.Form.NFC);
                String regex = (String) unix.invoke(null, glob);
                return Boolean.toString(Pattern.compile(regex).matcher(Path.of(path).toString()).matches());
            }
            return Boolean.toString(FileSystems.getDefault().getPathMatcher("glob:" + glob).matches(Path.of(path)));
        } catch (java.lang.reflect.InvocationTargetException e) {
            if (e.getCause() instanceof PatternSyntaxException syntax) return syntax(syntax);
            throw e;
        } catch (PatternSyntaxException e) {
            return syntax(e);
        } catch (InvalidPathException e) {
            return "path";
        }
    }

    private static String syntax(PatternSyntaxException e) {
        return "syntax:" + e.getIndex() + ":" + HEX.formatHex(e.getDescription().getBytes(StandardCharsets.UTF_8));
    }

    public static void main(String[] args) throws Exception {
        Method unix = Class.forName("sun.nio.fs.Globs").getDeclaredMethod("toUnixRegexPattern", String.class);
        unix.setAccessible(true);
        System.out.println("# " + System.getProperty("java.runtime.version") + " " + System.getProperty("os.name"));
        System.out.println("# id\tkind\tpattern-hex\tpath-hex\tdefault-JDK\tNFC-Linux-semantics");
        for (String line : Files.readAllLines(Path.of(args[0]), StandardCharsets.UTF_8)) {
            if (line.startsWith("#") || line.isEmpty()) continue;
            String[] fields = line.split("\t", -1);
            String glob = decode(fields[2]);
            String path = decode(fields[3]);
            System.out.println(line + "\t" + outcome(glob, path, unix, false) + "\t" + outcome(glob, path, unix, true));
        }
    }
}
