/*******************************************************************************
 * Reference data for `java_tim_sort_test.rs`: what `Collections.sort` does on a JVM.
 *
 *   javac -d <out> TimSortReference.java && java -cp <out> TimSortReference > cases.txt
 *
 * One case per line: `kind;input;output;comparisons;hash`. `input` and `output` are lists of
 * integers separated by commas, `output` is `!` if the sort throws the IllegalArgumentException
 * of TimSort ("Comparison method violates its general contract!"). `hash` covers the arguments
 * of every comparison in the order of the calls.
 *******************************************************************************/
import java.util.ArrayList;
import java.util.Collections;
import java.util.HashMap;
import java.util.List;
import java.util.Map;

public final class TimSortReference {

    private static int kind;
    private static int comparisons;
    private static long hash;
    private static final Map<Long, Integer> ANSWERS = new HashMap<>();

    private static long seed;

    private static int nextInt(final int bound) {
        seed = seed * 6364136223846793005L + 1442695040888963407L;
        return (int) ((seed >>> 33) % bound);
    }

    /**
     * Kind 0 is a total order with ties. Kind 1 answers "less" for both orders of two elements
     * with the same key, and remembers its answers. Kind 2 contradicts itself.
     */
    private static int compare(final int x, final int y) {
        comparisons++;
        hash = hash * 1000003L + x * 1009L + y;
        switch (kind) {
        case 0:
            return Integer.compare(x / 4, y / 4);
        case 1:
            if (x / 4 != y / 4) {
                return Integer.compare(x / 4, y / 4);
            }
            Integer answer = ANSWERS.get(x * 100000L + y);
            if (answer == null) {
                answer = -1;
                ANSWERS.put(x * 100000L + y, -1);
                ANSWERS.put(y * 100000L + x, 1);
            }
            return answer;
        default:
            return (int) ((x * 31L + y * 17L) % 3) - 1;
        }
    }

    /** Shape 0 is a shuffle, 1 is a few ascending runs, 2 is a few descending runs. */
    private static List<Integer> input(final int size, final int shape) {
        List<Integer> values = new ArrayList<>();
        for (int i = 0; i < size; i++) {
            values.add(i);
        }
        if (shape == 0) {
            for (int i = size - 1; i > 0; i--) {
                Collections.swap(values, i, nextInt(i + 1));
            }
            return values;
        }
        List<Integer> result = new ArrayList<>();
        int runs = 2 + nextInt(4);
        List<List<Integer>> parts = new ArrayList<>();
        for (int i = 0; i < runs; i++) {
            parts.add(new ArrayList<>());
        }
        for (int value : values) {
            parts.get(nextInt(runs)).add(value);
        }
        for (List<Integer> part : parts) {
            if (shape == 2) {
                Collections.reverse(part);
            }
            result.addAll(part);
        }
        return result;
    }

    private static String join(final List<Integer> values) {
        StringBuilder builder = new StringBuilder();
        for (int value : values) {
            if (builder.length() > 0) {
                builder.append(',');
            }
            builder.append(value);
        }
        return builder.toString();
    }

    public static void main(final String[] args) {
        int[] sizes = { 0, 1, 2, 3, 4, 5, 7, 8, 13, 16, 31, 32, 33, 47, 64, 65, 100, 128, 200, 300 };
        seed = 42;
        for (kind = 0; kind < 3; kind++) {
            for (int size : sizes) {
                for (int shape = 0; shape < 3; shape++) {
                    List<Integer> values = input(size, shape);
                    String input = join(values);
                    comparisons = 0;
                    hash = 0;
                    ANSWERS.clear();
                    String output;
                    try {
                        Collections.sort(values, TimSortReference::compare);
                        output = join(values);
                    } catch (IllegalArgumentException exception) {
                        output = "!";
                    }
                    System.out.println(kind + ";" + input + ";" + output + ";" + comparisons + ";" + hash);
                }
            }
        }
    }
}
