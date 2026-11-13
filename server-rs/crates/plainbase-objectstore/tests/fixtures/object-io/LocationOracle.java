import io.ktor.http.URLBuilder;
import io.ktor.http.URLBuilderKt;
import io.ktor.http.URLParserKt;
import io.ktor.http.URLProtocolKt;
import io.ktor.http.Url;
import io.ktor.http.UrlKt;
import java.nio.file.Files;
import java.nio.file.Path;

// java -cp "<install>/lib/*" LocationOracle.java locations.tsv
// Emulates one Ktor 3.5.2 HttpRedirect hop (takeFrom of the Location onto a copy of the current URL, downgrade
// check, authority comparison) plus the CIO Host header and connect port for the resolved URL.
class LocationOracle {
    static String chain(Throwable t) {
        StringBuilder out = new StringBuilder();
        for (Throwable c = t; c != null; c = c.getCause()) {
            if (out.length() > 0) out.append(" <- ");
            out.append(c.getClass().getSimpleName()).append(": ").append(c.getMessage());
        }
        return out.toString();
    }

    public static void main(String[] args) throws Exception {
        for (String row : Files.readAllLines(Path.of(args[0]))) {
            String[] f = row.split("\t", -1);
            StringBuilder line = new StringBuilder(f[0] + "\t" + f[1] + "\t");
            var cb = new URLBuilder();
            URLParserKt.takeFrom(cb, f[0]);
            Url current = cb.build();
            var next = new URLBuilder();
            URLParserKt.takeFrom(next, f[0]);
            next.getParameters().clear();
            try {
                URLParserKt.takeFrom(next, f[1]);
            } catch (Throwable t) {
                System.out.println(line.append("ERR ").append(chain(t)));
                continue;
            }
            Url n;
            try {
                n = next.build();
            } catch (Throwable t) {
                System.out.println(line.append("BUILD-ERR ").append(chain(t)));
                continue;
            }
            boolean downgrade = URLProtocolKt.isSecure(current.getProtocol()) && !URLProtocolKt.isSecure(n.getProtocol());
            String a = UrlKt.getAuthority(current);
            String b = URLBuilderKt.getAuthority(next);
            int port = n.getPort();
            String host = n.getHost();
            String hostHeader = n.getProtocol().getDefaultPort() == port ? host : host + ":" + port;
            line.append("next=").append(n.toString().split("#", -1)[0])
                .append(" port=").append(port)
                .append(" Host=").append(hostHeader)
                .append(" cur=").append(a)
                .append(" nextAuth=").append(b)
                .append(" removeAuth=").append(!a.equals(b))
                .append(" downgrade=").append(downgrade);
            System.out.println(line);
        }
    }
}
