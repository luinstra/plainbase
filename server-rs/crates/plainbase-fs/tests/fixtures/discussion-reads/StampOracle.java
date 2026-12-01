// From this directory: java StampOracle.java > stamp.tsv
// Uses synthetic Unix attributes so the expected digest is independent of the host filesystem.
import java.io.ByteArrayOutputStream;
import java.io.DataOutputStream;
import java.nio.charset.StandardCharsets;
import java.security.MessageDigest;
import java.util.HexFormat;
import java.util.List;

class StampOracle {
    record Entry(String name, String kind, long size, long modified, long device, long inode) {
        String keyText() {
            return kind.equals("regular") ? key(device, inode) : "";
        }

        String fixture() {
            return String.join(":", name, kind, Long.toString(size), Long.toString(modified),
                    Long.toString(device), Long.toString(inode));
        }
    }

    static void text(DataOutputStream output, String value) throws Exception {
        byte[] bytes = value.getBytes(StandardCharsets.UTF_8);
        output.writeInt(bytes.length);
        output.write(bytes);
    }

    static String key(long device, long inode) {
        return "(dev=" + Long.toHexString(device) + ",ino=" + inode + ")";
    }

    static void stamp(String name, List<Entry> entries) throws Exception {
        long size = 4096;
        long modified = -5_000_000_001L;
        long device = 0xCAFE;
        long inode = 42;
        var bytes = new ByteArrayOutputStream();
        try (var output = new DataOutputStream(bytes)) {
            text(output, "directory");
            output.writeLong(size);
            output.writeLong(modified);
            text(output, key(device, inode));
            output.writeInt(entries.size());
            for (var entry : entries) {
                text(output, entry.name());
                text(output, entry.kind());
                output.writeLong(entry.size());
                output.writeLong(entry.modified());
                text(output, entry.keyText());
            }
        }
        var digest = MessageDigest.getInstance("SHA-256").digest(bytes.toByteArray());
        var fields = new java.util.ArrayList<>(List.of(name, "sha256:" + HexFormat.of().formatHex(digest),
                Long.toString(size), Long.toString(modified), Long.toString(device), Long.toString(inode)));
        entries.stream().map(Entry::fixture).forEach(fields::add);
        System.out.println(String.join("\t", fields));
    }

    public static void main(String[] args) throws Exception {
        var marker = new Entry("discussion.md", "regular", 123, -987_654_321, -1, -2);
        var link = new Entry("01900000-0000-7000-8000-000000000002.md", "symlink", 0, 0, 0, 0);
        stamp("empty", List.of());
        stamp("regular", List.of(marker));
        stamp("link_and_regular", List.of(link, marker));
    }
}
