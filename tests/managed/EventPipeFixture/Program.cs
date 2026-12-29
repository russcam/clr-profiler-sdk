// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

using System.Diagnostics;
using System.Diagnostics.Tracing;
using Microsoft.Diagnostics.NETCore.Client;
using Microsoft.Diagnostics.Tracing;

namespace EventPipeFixture;

// The events that the EventPipe example listens for. Its session asks for the keyword
// Work at the informational level, so it gets Work and Stop and neither of the others.
[EventSource(Name = "Clr-Profiler-Sdk-Fixture")]
internal sealed class FixtureEvents : System.Diagnostics.Tracing.EventSource
{
    public static class Keywords
    {
        public const EventKeywords Work = (EventKeywords)0x1;
        public const EventKeywords Quiet = (EventKeywords)0x2;
    }

    [Event(1, Level = EventLevel.Informational, Keywords = Keywords.Work)]
    public void Work(int sequence, string text, long value) => WriteEvent(1, sequence, text, value);

    [Event(2, Level = EventLevel.Informational, Keywords = Keywords.Quiet)]
    public void Quiet(int sequence) => WriteEvent(2, sequence);

    [Event(3, Level = EventLevel.Verbose, Keywords = Keywords.Work)]
    public void Chatty(int sequence) => WriteEvent(3, sequence);

    // Asks the example to stop its session, from a thread of its own.
    [Event(4, Level = EventLevel.Informational, Keywords = Keywords.Work)]
    public void Stop() => WriteEvent(4);
}

// Reads the provider of the example as dotnet-trace would: through a session on the
// diagnostics port of this process, parsed by the reader of that tool. The example writes
// an Echo and a Parts event for each Work event that reaches it, and a Beat now and then
// from a thread of its own.
internal sealed class Reader
{
    public const string Provider = "Clr-Profiler-Sdk-Example";

    private readonly EventPipeSession session;
    private readonly Thread thread;
    private readonly object gate = new();
    private readonly SortedSet<string> names = new(StringComparer.Ordinal);
    private readonly List<string> mismatches = new();
    private int echo, parts, beats, runtime, other;
    private long sum, lastBeat;
    private string? failure;

    public Reader()
    {
        var client = new DiagnosticsClient(Environment.ProcessId);
        var providers = new[] { new EventPipeProvider(Provider, EventLevel.Verbose, -1) };
        session = client.StartEventPipeSession(providers, requestRundown: false, circularBufferMB: 16);
        thread = new Thread(Read) { IsBackground = true, Name = "fixture-reader" };
        thread.Start();
    }

    // How many Work events the reader has seen both events of the example for.
    public int Echoed { get { lock (gate) return Math.Min(echo, parts); } }
    public int Beats { get { lock (gate) return beats; } }

    private void Read()
    {
        try
        {
            using var source = new EventPipeEventSource(session.EventStream);
            source.Dynamic.All += OnEvent;
            source.Process();
        }
        catch (Exception exception)
        {
            lock (gate) failure = $"{exception.GetType().Name}: {exception.Message}";
        }
    }

    // What the example writes for the Work event of a sequence number.
    public static object[] Expected(int sequence) => new object[]
    {
        sequence,
        Program.Text(sequence),
        Program.Value(sequence),
        sequence / 2.0,
        sequence % 2 == 0,
        new Guid(sequence, 0x1234, 0x5678, 1, 2, 3, 4, 5, 6, 7, 8),
        new DateTime(2026, 1, 1, 0, 0, 0, DateTimeKind.Utc).AddSeconds(sequence),
        (char)('A' + sequence % 26),
    };

    public static readonly string[] Fields = { "Sequence", "Text", "Value", "Half", "Even", "Id", "When", "Letter" };

    // What the example writes beside it: two arrays, and a value after them.
    public static object[] ExpectedParts(int sequence) => new object[]
    {
        sequence,
        Enumerable.Range(sequence, sequence % 4).Select(number => (ushort)number).ToArray(),
        new[] { "part", Program.Text(sequence) },
        -sequence,
    };

    public static readonly string[] PartFields = { "Sequence", "Numbers", "Names", "After" };

    private static object? Normal(object? value) => value switch
    {
        DateTime time => time.ToUniversalTime(),
        _ => value,
    };

    private static bool Same(object? read, object expected) => expected switch
    {
        ushort[] numbers => read is ushort[] other && numbers.SequenceEqual(other),
        string[] names => read is string[] other && names.SequenceEqual(other),
        _ => Equals(Normal(read), expected),
    };

    // Compares an event with what the example writes for its sequence number, which is the
    // first value of the event.
    private int Check(TraceEvent data, string[] fields, Func<int, object[]> values)
    {
        var sequence = data.PayloadNames.Length > 0 && data.PayloadValue(0) is int number ? number : -1;
        var expected = values(sequence);
        if (!data.PayloadNames.SequenceEqual(fields))
            mismatches.Add($"{data.EventName}:{sequence}:names={string.Join("|", data.PayloadNames)}");
        else
            for (int i = 0; i < expected.Length; i++)
                if (!Same(data.PayloadValue(i), expected[i]))
                    mismatches.Add($"{data.EventName}:{sequence}:{fields[i]}={data.PayloadValue(i)}");
        return sequence;
    }

    private void OnEvent(TraceEvent data)
    {
        lock (gate)
        {
            if (data.ProviderName != Provider)
            {
                // The runtime says what the process is whenever a session stops, to every
                // session. Nothing else was asked for.
                if (data.ProviderName == "Microsoft-DotNETCore-EventPipe") runtime++;
                else other++;
                return;
            }
            names.Add($"{(int)data.ID}:{data.EventName}");
            switch ((int)data.ID)
            {
                case 1:
                    echo++;
                    sum += Check(data, Fields, Expected);
                    break;
                case 3:
                    parts++;
                    Check(data, PartFields, ExpectedParts);
                    break;
                case 2:
                    beats++;
                    // Each beat carries its number, and the numbers only go up.
                    var beat = data.PayloadNames.Length == 1 ? Convert.ToInt64(data.PayloadValue(0)) : -1;
                    if (beat <= lastBeat) mismatches.Add($"beat={beat}<={lastBeat}");
                    lastBeat = beat;
                    break;
                default:
                    other++;
                    break;
            }
        }
    }

    public void Finish()
    {
        session.Stop();
        if (!thread.Join(TimeSpan.FromSeconds(10)))
            lock (gate) failure ??= "the reader did not finish";
        lock (gate)
        {
            Console.WriteLine(
                $"EVENTPIPE_FIXTURE_READ echo={echo} sum={sum} parts={parts} beats={beats} runtime={runtime} other={other} " +
                $"mismatched={mismatches.Count} names={string.Join(",", names)} failure={failure ?? "none"}");
            foreach (var mismatch in mismatches.Take(8)) Console.WriteLine($"EVENTPIPE_FIXTURE_MISMATCH {mismatch}");
        }
    }
}

internal static class Program
{
    private const int Count = 64;
    private const int Late = 8;

    public static string Text(int sequence) => $"work-{sequence}-\u00e9\U0001F980";
    public static long Value(int sequence) => sequence * 1_000_000_007L;

    private static bool Wait(Func<bool> done)
    {
        var waited = Stopwatch.StartNew();
        while (!done())
        {
            if (waited.Elapsed > TimeSpan.FromSeconds(10)) return false;
            Thread.Sleep(1);
        }
        return true;
    }

    private static int Main()
    {
        var reader = new Reader();
        using var events = new FixtureEvents();
        // A session of the example, which starts with the runtime, already listens: the source
        // is enabled from the moment that it exists. Without a profiler nothing listens.
        bool listened = events.IsEnabled(EventLevel.Informational, FixtureEvents.Keywords.Work);
        // The session did not ask for these.
        bool quiet = events.IsEnabled(EventLevel.Informational, FixtureEvents.Keywords.Quiet);
        bool chatty = events.IsEnabled(EventLevel.Verbose, FixtureEvents.Keywords.Work);
        long sum = 0;
        for (int sequence = 1; sequence <= Count; sequence++)
        {
            events.Work(sequence, Text(sequence), Value(sequence));
            events.Quiet(sequence);
            events.Chatty(sequence);
            sum += sequence;
        }
        Console.WriteLine($"EVENTPIPE_FIXTURE_WROTE work={Count} sum={sum} listened={listened} quiet={quiet} chatty={chatty}");

        // The example writes two events of its own for each Work event that reaches it, and
        // beats from a thread of its own. Wait for the reader to see them.
        int expected = listened ? Count : 0;
        bool read = Wait(() => reader.Echoed >= expected && (!listened || reader.Beats > 0));

        // The example stops its session on a thread of its own. Nothing else listens to this
        // source, so it is disabled once the session is gone.
        events.Stop();
        bool stopped = Wait(() => !events.IsEnabled());
        for (int sequence = Count + 1; sequence <= Count + Late; sequence++)
            events.Work(sequence, Text(sequence), Value(sequence));
        Console.WriteLine($"EVENTPIPE_FIXTURE_STOPPED read={read} stopped={stopped} late={Late}");
        reader.Finish();
        return 0;
    }
}
