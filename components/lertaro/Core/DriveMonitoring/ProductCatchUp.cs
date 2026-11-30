using System.Diagnostics;

namespace Lertaro.Core.DriveMonitoring;

internal static class ProductCatchUp
{
    internal const int UnresponsiveExitCode = 38;
    internal static readonly TimeSpan StallLimit = TimeSpan.FromSeconds(60);
    internal static readonly TimeSpan CloseLimit = TimeSpan.FromSeconds(8);

    internal static async Task WaitAsync(UsnMonitor monitor, ReadOnlySingleSourceOwner owner,
        long from, long target, ProductFactoryMetrics metrics, Task parentEnded,
        CancellationToken cancel, TimeSpan stallLimit)
    {
        long previous = from;
        long lastAdvance = Stopwatch.GetTimestamp();
        metrics.ReportCatchUp(from, target, previous, lastAdvance);
        var sampleInterval = TimeSpan.FromMilliseconds(Math.Min(100, stallLimit.TotalMilliseconds));
        while (true)
        {
            cancel.ThrowIfCancellationRequested();
            if (parentEnded.IsCompleted || !owner.IsQueryAvailable)
                throw new ProductSourceStartException("catching_up", monitor.ReadOnlyFailure ?? "observer_unavailable", null);
            long observed = monitor.ReadOnlyObservedCursor;
            if (observed > previous)
            {
                previous = observed;
                lastAdvance = Stopwatch.GetTimestamp();
                metrics.ReportCatchUp(from, target, observed, lastAdvance);
            }
            if (observed >= target) return;
            if (Stopwatch.GetElapsedTime(lastAdvance) >= stallLimit)
                throw new ProductSourceStartException("catching_up", "journal_catchup_stalled", null);
            await Task.Delay(sampleInterval, cancel);
        }
    }
}
