import java.nio.file.Files;
import java.nio.file.Path;

import org.eclipse.elk.alg.disco.options.DisCoMetaDataProvider;
import org.eclipse.elk.alg.force.options.ForceMetaDataProvider;
import org.eclipse.elk.alg.force.options.StressMetaDataProvider;
import org.eclipse.elk.alg.layered.options.LayeredMetaDataProvider;
import org.eclipse.elk.alg.mrtree.options.MrTreeMetaDataProvider;
import org.eclipse.elk.alg.radial.options.RadialMetaDataProvider;
import org.eclipse.elk.alg.rectpacking.options.RectPackingMetaDataProvider;
import org.eclipse.elk.alg.spore.options.SporeMetaDataProvider;
import org.eclipse.elk.alg.topdownpacking.options.TopdownpackingMetaDataProvider;
import org.eclipse.elk.alg.vertiflex.options.VertiFlexMetaDataProvider;
import org.eclipse.elk.core.RecursiveGraphLayoutEngine;
import org.eclipse.elk.core.data.LayoutMetaDataService;
import org.eclipse.elk.core.util.BasicProgressMonitor;
import org.eclipse.elk.core.util.Maybe;
import org.eclipse.elk.graph.ElkNode;
import org.eclipse.elk.graph.json.ElkGraphJson;
import org.eclipse.elk.graph.json.JsonImporter;

import com.google.gson.JsonObject;
import com.google.gson.JsonParser;

/**
 * Lays out one JSON graph with ELK Java, the way the JSON API of ELK does it (import, recursive
 * layout engine, transfer of the layout back to the JSON object). Prints one of:
 *
 * <pre>
 * LAYOUT &lt;laid-out graph on one line, with NaN and Infinity as Java writes them&gt;
 * ERROR &lt;exception class&gt;: &lt;message&gt;
 * AT &lt;first stack frame of the exception in org.eclipse.elk&gt;
 * </pre>
 *
 * Used by {@code tests/upstream_issues/verify.py}, which runs one JVM for every run of a case so
 * that a layout that does not finish can be stopped and identity hash codes differ between runs.
 */
public final class UpstreamProbe {
    public static void main(final String[] args) throws Exception {
        LayoutMetaDataService.getInstance().registerLayoutMetaDataProviders(
                new LayeredMetaDataProvider(), new ForceMetaDataProvider(), new StressMetaDataProvider(),
                new MrTreeMetaDataProvider(), new RadialMetaDataProvider(), new RectPackingMetaDataProvider(),
                new SporeMetaDataProvider(), new DisCoMetaDataProvider(), new TopdownpackingMetaDataProvider(),
                new VertiFlexMetaDataProvider());
        JsonObject json = JsonParser.parseString(Files.readString(Path.of(args[0]))).getAsJsonObject();
        try {
            Maybe<JsonImporter> importer = new Maybe<>();
            ElkNode graph = ElkGraphJson.forGraph(json).rememberImporter(importer).toElk();
            new RecursiveGraphLayoutEngine().layout(graph, new BasicProgressMonitor());
            importer.get().transferLayout(graph);
            System.out.println("LAYOUT " + json);
        } catch (Throwable throwable) {
            String message = throwable.getMessage();
            System.out.println("ERROR " + throwable.getClass().getName()
                    + (message == null ? "" : ": " + message.replace('\n', ' ')));
            for (StackTraceElement frame : throwable.getStackTrace()) {
                if (frame.getClassName().startsWith("org.eclipse.elk.")) {
                    System.out.println("AT " + frame.getClassName() + "." + frame.getMethodName());
                    break;
                }
            }
        }
    }
}
