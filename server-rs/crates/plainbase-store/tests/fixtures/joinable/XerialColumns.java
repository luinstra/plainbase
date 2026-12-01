// Regenerate from the worktree root, using sqlite-jdbc 3.53.4.0 and slf4j-api 2.0.18 on CLASSPATH:
// java -Djava.io.tmpdir=server-rs/target -cp "$CLASSPATH" \
//   server-rs/crates/plainbase-store/tests/fixtures/joinable/XerialColumns.java \
//   > server-rs/crates/plainbase-store/tests/fixtures/joinable/xerial-columns.tsv
// No Kotlin code intervenes between SQLDelight's JdbcCursor and these ResultSet getters.
import java.nio.charset.StandardCharsets;
import java.sql.DriverManager;
import java.util.HexFormat;

class XerialColumns {
    private static String hex(byte[] bytes) {
        return bytes == null ? "null" : HexFormat.of().formatHex(bytes);
    }

    public static void main(String[] args) throws Exception {
        String[] expressions = {
            "NULL", "X''", "X'41c08042'", "X'410042'", "'42tail'",
            "'-12.75suffix'", "'bogus'", "42", "1.25", "1.0e20", "'１２'"
        };
        try (var connection = DriverManager.getConnection("jdbc:sqlite::memory:")) {
            System.out.println("# expression\tgetString UTF-8 hex\tgetBytes hex\tgetLong");
            for (String expression : expressions) {
                try (var statement = connection.createStatement();
                     var row = statement.executeQuery("SELECT " + expression)) {
                    row.next();
                    String text = row.getString(1);
                    System.out.println(expression + "\t" + hex(text == null ? null : text.getBytes(StandardCharsets.UTF_8))
                        + "\t" + hex(row.getBytes(1)) + "\t" + row.getLong(1));
                }
            }
        }
    }
}
