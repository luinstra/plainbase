import java.nio.charset.StandardCharsets;
import java.sql.*;
import java.util.HexFormat;

/**
 * Regenerate from the repository root using the pinned sqlite-jdbc jar (no Gradle invocation):
 * java -cp "$SQLITE_JDBC_JAR" server-rs/crates/plainbase-store/tests/fixtures/retirement/ColumnOracle.java > server-rs/crates/plainbase-store/tests/fixtures/retirement/columns.tsv
 * SQLDelight JdbcCursor delegates getBytes/getString/getLong/getBoolean to these JDBC methods.
 */
class ColumnOracle {
    public static void main(String[] args) throws Exception {
        Class.forName("org.sqlite.JDBC");
        try (Connection connection = DriverManager.getConnection("jdbc:sqlite::memory:")) {
            for (String expression : new String[] {
                "CAST('abcdefghijklmnop' AS TEXT)", "X'6d61696e'", "X'c0af'", "42", "1.5",
                "-0.5", "1e100", "CAST('  +12tail' AS TEXT)", "X'2d3231'",
                "CAST('not-a-number' AS TEXT)", "4294967296", "NULL"
            }) {
                try (Statement statement = connection.createStatement();
                     ResultSet row = statement.executeQuery("SELECT " + expression)) {
                    row.next();
                    byte[] bytes = row.getBytes(1);
                    String text = row.getString(1);
                    long number = row.getLong(1);
                    boolean missing = row.wasNull();
                    boolean bool = row.getBoolean(1);
                    System.out.println(expression + "\t" + hex(bytes) + "\t" +
                        hex(text == null ? null : text.getBytes(StandardCharsets.UTF_8)) + "\t" +
                        (missing ? "NULL" : Long.toString(number)) + "\t" + (missing ? "NULL" : bool));
                }
            }
        }
    }
    static String hex(byte[] bytes) {
        return bytes == null ? "NULL" : HexFormat.of().formatHex(bytes);
    }
}
