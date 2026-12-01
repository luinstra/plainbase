import java.io.BufferedReader;
import java.io.InputStreamReader;
import java.nio.channels.FileChannel;
import java.nio.channels.FileLock;
import java.nio.channels.OverlappingFileLockException;
import java.nio.file.LinkOption;
import java.nio.file.Path;
import java.nio.file.StandardOpenOption;

/**
 * Makes the same calls as server/.../frameworks/filesystem/DataDirLock.kt.
 * Run directly with a JDK: java LockProbe.java try <marker-path> (or hold <marker-path>).
 * The Rust test runs both directions against fresh directories; no frozen output is needed.
 *
 *   hold <path> [seconds]       tryAcquireWith tier: open(CREATE, WRITE), tryLock(). Holds until stdin EOF, or for N seconds.
 *   hold-safe <path> [seconds]  tryAcquireExistingSafe tier: open(WRITE, NOFOLLOW_LINKS), tryLock().
 *   try <path>                  open(CREATE, WRITE), tryLock(), report, exit.
 *   try-safe <path>             open(WRITE, NOFOLLOW_LINKS), tryLock(), report, exit.
 *
 * While holding (stdin mode) it accepts commands, one per line:
 *   reopen-close    open the marker READ and close it (any second descriptor)
 *   trylock-second  exactly tryAcquireWith's same-JVM path: open(CREATE, WRITE), tryLock()
 *                   -> OverlappingFileLockException -> channel.close()
 *   valid           print lock.isValid() and channel.isOpen()
 */
public class LockProbe {
    public static void main(String[] args) throws Exception {
        String mode = args[0];
        Path path = Path.of(args[1]);
        long pid = ProcessHandle.current().pid();
        boolean safe = mode.endsWith("-safe");
        FileChannel channel = safe
            ? FileChannel.open(path, StandardOpenOption.WRITE, LinkOption.NOFOLLOW_LINKS)
            : FileChannel.open(path, StandardOpenOption.CREATE, StandardOpenOption.WRITE);
        FileLock lock;
        try {
            lock = channel.tryLock();
        } catch (OverlappingFileLockException e) {
            System.out.println("REFUSED jvm pid=" + pid + " exception=OverlappingFileLockException");
            channel.close();
            return;
        }
        String jvm = System.getProperty("java.vm.name") + " " + System.getProperty("java.runtime.version");
        if (lock == null) {
            System.out.println("REFUSED jvm pid=" + pid + " tryLock=null (" + jvm + ")");
            channel.close();
            return;
        }
        if (mode.startsWith("try")) {
            System.out.println("ACQUIRED jvm pid=" + pid + " lock=" + describe(lock) + " (" + jvm + ")");
            lock.release();
            channel.close();
            return;
        }
        System.out.println("HELD jvm pid=" + pid + " lock=" + describe(lock) + " (" + jvm + ")");
        System.out.flush();
        if (args.length > 2) {
            Thread.sleep(Long.parseLong(args[2]) * 1000);
        } else {
            BufferedReader in = new BufferedReader(new InputStreamReader(System.in));
            String line;
            while ((line = in.readLine()) != null) {
                switch (line.trim()) {
                    case "reopen-close" -> {
                        FileChannel.open(path, StandardOpenOption.READ).close();
                        System.out.println("DONE reopen-close valid=" + lock.isValid());
                    }
                    case "trylock-second" -> {
                        FileChannel second = FileChannel.open(path, StandardOpenOption.CREATE, StandardOpenOption.WRITE);
                        String outcome;
                        try {
                            FileLock l2 = second.tryLock();
                            outcome = l2 == null ? "null" : "acquired";
                        } catch (OverlappingFileLockException e) {
                            outcome = "OverlappingFileLockException";
                        }
                        second.close();
                        System.out.println("DONE trylock-second outcome=" + outcome + " second-closed valid=" + lock.isValid());
                    }
                    case "valid" -> System.out.println("DONE valid=" + lock.isValid() + " channelOpen=" + channel.isOpen());
                    default -> System.out.println("UNKNOWN " + line);
                }
                System.out.flush();
            }
        }
        lock.release();
        channel.close();
    }

    private static String describe(FileLock lock) {
        return "[pos=" + lock.position() + " size=" + lock.size() + " shared=" + lock.isShared() + "]";
    }
}
