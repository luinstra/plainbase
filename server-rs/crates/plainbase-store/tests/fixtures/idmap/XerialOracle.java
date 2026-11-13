import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.sql.DriverManager;
import java.util.HexFormat;

/**
 * Regenerate beside this source (JDK 25, sqlite-jdbc 3.53.4.0):
 * java --class-path /path/to/sqlite-jdbc-3.53.4.0.jar XerialOracle.java > coercions.tsv
 *
 * SQLDelight JdbcCursor delegates these getters to ResultSet; no Kotlin classes are needed.
 * Inputs cover distinct coercions, including JDBC's 32-bit boolean conversion and malformed UTF-8.
 * xerial may extract its native library: keep java.io.tmpdir inside this worktree when running it.
 */
class XerialOracle {
    public static void main(String[] args) throws Exception {
        try (var db = DriverManager.getConnection("jdbc:sqlite::memory:")) {
            for (var line : Files.readAllLines(Path.of("coercions-input.tsv"))) {
                var fields = line.split("\t", -1);
                try (var statement = db.createStatement();
                     var row = statement.executeQuery("SELECT " + fields[1] + " AS value")) {
                    row.next();
                    var bytes = row.getBytes(1);
                    var text = row.getString(1);
                    var number = row.getLong(1);
                    var bool = row.getBoolean(1);
                    System.out.println(fields[0] + "\t" + fields[1] + "\t"
                        + (bytes == null ? "NULL" : HexFormat.of().formatHex(bytes)) + "\t"
                        + (text == null ? "NULL" : HexFormat.of().formatHex(text.getBytes(StandardCharsets.UTF_8)))
                        + "\t" + number + "\t" + bool);
                }
            }
        }
    }
}
