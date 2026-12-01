import java.time.Instant;
import java.time.ZoneOffset;
import java.time.format.DateTimeFormatter;

// Regenerate from this directory with: java TimeOracle.java > epoch_millis.tsv
class TimeOracle {
    public static void main(String[] args) {
        var format = DateTimeFormatter.ofPattern("uuuu-MM-dd'T'HH:mm:ss.SSS'Z'")
            .withZone(ZoneOffset.UTC);
        long[] cases = {
            Long.MIN_VALUE, -62198755200000L, -62167219200000L, -1L, 0L,
            951782400123L, 253402300799999L, 253402300800000L, Long.MAX_VALUE
        };
        for (long epochMillis : cases) {
            System.out.println(epochMillis + "\t" + format.format(Instant.ofEpochMilli(epochMillis)));
        }
    }
}
