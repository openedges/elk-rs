import java.nio.file.Files;
import java.nio.file.Path;

import org.eclipse.elk.alg.layered.options.LayeredMetaDataProvider;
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
 * Lays out JSON graphs with ELK Java. For each file given, prints a line {@code == <file>}
 * and then either the laid-out graph on one line or {@code ERROR <exception>}.
 */
public final class LayoutProbe {
    public static void main(final String[] args) throws Exception {
        LayoutMetaDataService.getInstance().registerLayoutMetaDataProviders(new LayeredMetaDataProvider());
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
