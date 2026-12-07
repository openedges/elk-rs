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
 * Lays out JSON graphs with ELK Java and every layout algorithm of it. For each file given, prints a line {@code == <file>}
 * and then either the laid-out graph on one line or {@code ERROR <exception>}.
 */
public final class LayoutProbe {
    public static void main(final String[] args) throws Exception {
        LayoutMetaDataService.getInstance().registerLayoutMetaDataProviders(
                new LayeredMetaDataProvider(), new ForceMetaDataProvider(), new StressMetaDataProvider(),
                new MrTreeMetaDataProvider(), new RadialMetaDataProvider(), new RectPackingMetaDataProvider(),
                new SporeMetaDataProvider(), new DisCoMetaDataProvider(), new TopdownpackingMetaDataProvider(),
                new VertiFlexMetaDataProvider());
        for (String file : args) {
            System.out.println("== " + file);
            try {
                JsonObject json = JsonParser.parseString(Files.readString(Path.of(file))).getAsJsonObject();
                Maybe<JsonImporter> importer = new Maybe<>();
                ElkNode graph = ElkGraphJson.forGraph(json).rememberImporter(importer).toElk();
                new RecursiveGraphLayoutEngine().layout(graph, new BasicProgressMonitor());
                importer.get().transferLayout(graph);
                System.out.println(json);
            } catch (Throwable throwable) {
                System.out.println("ERROR " + throwable);
            }
        }
    }
}
