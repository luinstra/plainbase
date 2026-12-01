import com.plainbase.frameworks.net.RemoteAddress;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.Arrays;
import java.util.HexFormat;

// Recompute the classification column from the unchanged corpus inputs using the compiled Kotlin helper.
class RemoteAddressOracle {
    public static void main(String[] args) throws Exception {
        int count = 0;
        for (var row : Files.readAllLines(Path.of(args[0]))) {
            var cells = row.split("\t", -1);
            var inputs = Arrays.stream(cells, 1, cells.length - 1)
                .map(hex -> new String(HexFormat.of().parseHex(hex), StandardCharsets.UTF_8)).toList();
            boolean result = switch (cells[0]) {
                case "loopback" -> RemoteAddress.INSTANCE.isLoopbackAddress(inputs.getFirst());
                case "bind" -> RemoteAddress.INSTANCE.isNonLoopbackBind(inputs.getFirst());
                case "parse" -> RemoteAddress.INSTANCE.isParseableCidr(inputs.getFirst());
                case "cidr" -> RemoteAddress.INSTANCE.isInAnyCidr(inputs.getFirst(), inputs.subList(1, inputs.size()));
                case "proto" -> RemoteAddress.INSTANCE.forwardedProtoIsHttps(inputs);
                default -> throw new AssertionError("unknown corpus mode");
            };
            System.out.println(row.substring(0, row.lastIndexOf('\t') + 1) + result);
            count++;
        }
        if (count != 924) throw new AssertionError("corpus count: " + count);
    }
}
