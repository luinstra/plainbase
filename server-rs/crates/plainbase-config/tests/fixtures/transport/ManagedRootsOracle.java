import com.plainbase.domain.root.HistoryMode;
import com.plainbase.domain.root.Root;
import com.plainbase.domain.root.RootBackend;
import com.plainbase.frameworks.config.ManagedRootsFile;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.List;

// Run with the compiled Kotlin server and its runtime jars on the classpath, passing this fixture directory.
class ManagedRootsOracle {
    public static void main(String[] args) throws Exception {
        var constructor = Root.class.getConstructor(String.class, RootBackend.class, boolean.class,
            HistoryMode.class, String.class, List.class, List.class, java.util.Map.class,
            boolean.class, int.class, kotlin.jvm.internal.DefaultConstructorMarker.class);
        int cases = 0;
        for (var name : List.of("alpha", "beta", "wrong")) {
            var root = constructor.newInstance(name, new RootBackend.Local(Path.of("/tmp/" + name.charAt(0))),
                true, HistoryMode.OFF, null, null, null, null, false, 0x1f0, null);
            Files.writeString(Path.of(args[0], name + ".txt"), ManagedRootsFile.INSTANCE.serialize(List.of(root)));
            cases++;
        }
        Files.writeString(Path.of(args[0], "partial.txt"), "roots {\n  \"beta\" {\n    back");
        Files.writeString(Path.of(args[0], "partial-first.txt"), "roots {\n  \"alph");
        if (cases != 3) throw new AssertionError("fixture count");
    }
}
