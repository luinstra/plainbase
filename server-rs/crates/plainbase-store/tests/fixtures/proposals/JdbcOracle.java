// Regenerate from the worktree root with the cached xerial sqlite-jdbc and slf4j-api jars on CLASSPATH:
// java -cp "$CLASSPATH" server-rs/crates/plainbase-store/tests/fixtures/proposals/JdbcOracle.java \
//   > server-rs/crates/plainbase-store/tests/fixtures/proposals/jdbc.tsv
// Inputs are SQLite expressions, one per line in jdbc-input.sql beside this program.
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.sql.DriverManager;
import java.util.HexFormat;

class JdbcOracle {
    public static void main(String[] args) throws Exception {
        Class.forName("org.sqlite.JDBC");
        var dir = Path.of("server-rs/crates/plainbase-store/tests/fixtures/proposals");
        try (var connection = DriverManager.getConnection("jdbc:sqlite::memory:")) {
            for (var expression : Files.readAllLines(dir.resolve("jdbc-input.sql"))) {
                try (var statement = connection.createStatement();
                     var row = statement.executeQuery("SELECT " + expression)) {
                    row.next();
                    var bytes = row.getBytes(1);
                    var text = row.getString(1);
                    System.out.println(expression + "\t" +
                        (bytes == null ? "null" : HexFormat.of().formatHex(bytes)) + "\t" +
                        (text == null ? "null" : HexFormat.of().formatHex(text.getBytes(StandardCharsets.UTF_8))) +
                        "\t" + row.getLong(1));
                }
            }
        }
    }
}
