using System.Runtime.InteropServices;
using Microsoft.Win32.SafeHandles;
using Lertaro.Core.Indexer.Usn;

namespace Lertaro.Core.DriveMonitoring;

public class UsnMonitor : IDisposable
{
    private readonly string _drive;
    private readonly ulong _journalId;
    private long _startUsn;
    private readonly UsnIndexer _indexer;
    private readonly CancellationToken _token;
    // The caller's token, not the loop's: a give-up arms a recovery that has to outlive this monitor, and
    // the loop token is cancelled as soon as the monitor is disposed. See DriveArrivalRecovery.
    private readonly CancellationToken _parentToken;
    private readonly Action<string>? _onReindexRequired;
    private readonly Func<SafeFileHandle, bool>? _onVolumeOpened;
    private readonly UsnMonitorHandleState _handleState = new();
    // Own token (linked to the caller's), so Dispose can stop the loop itself -- see MonitorLoopJoin.
    private readonly CancellationTokenSource _loopCts;
    private Task _loop = Task.CompletedTask;
    private int _disposed;
    private int _started;
    private Func<CancellationToken,Task<byte[]>>? _fixtureRead;
    internal void BindReadOnlyFixture(Func<CancellationToken,Task<byte[]>> read){if(_strictReadOnly||_started!=0||_disposed!=0)throw new InvalidOperationException("fixture_binding_state");_strictReadOnly=true;_fixtureRead=read;}
    private readonly SemaphoreSlim _strictBatchGate=new(1,1);
    // Only mutation admission, never acquired by queries. For bounded-memory large
    // rollovers, leave the next frame in the journal/read buffer; never drop its cursor.
    private readonly SemaphoreSlim _strictMutationGate=new(1,1);
    internal IDisposable PauseReadOnlyMutations()
    {
        _strictMutationGate.Wait();
        return new MutationLease(_strictMutationGate);
    }
    private sealed class MutationLease(SemaphoreSlim gate):IDisposable
    { SemaphoreSlim? held=gate; public void Dispose()=>Interlocked.Exchange(ref held,null)?.Release(); }
    internal Task ReadOnlyCompletion => _loop;
    internal long ReadOnlyObservedCursor=>Interlocked.Read(ref _startUsn);
    private long _readOnlyCheckpointFloor = -1;
    internal long ReadOnlyCheckpointFloor => Interlocked.Read(ref _readOnlyCheckpointFloor);
    private ProductOutputExclusion? _productOutput;
    internal void BindProductOutput(ProductOutputExclusion exclusion){if(Volatile.Read(ref _started)!=0)throw new InvalidOperationException("output_policy_after_start");_productOutput=exclusion;}

    internal bool IsBoundReadOnlySource(UsnIndexer indexer,string drive)=>_strictReadOnly&&((_boundReadOnlyHandle is not null&&_boundIdentity is not null)||_fixtureRead is not null)&&ReferenceEquals(_indexer,indexer)&&_drive==drive&&Volatile.Read(ref _started)==0;
    // Explicit QA single-source policy. Never used by the default service path.
    private SafeFileHandle? _boundReadOnlyHandle;
    private Func<SafeFileHandle, bool>? _boundIdentity;
    private bool _strictReadOnly;
    public string? ReadOnlyFailure { get; private set; }
    public bool ReadOnlyLoopCompleted => _loop.IsCompleted;
    internal void BindReadOnlyHandle(SafeFileHandle handle, Func<SafeFileHandle, bool> identity)
    {
        if (_strictReadOnly || Volatile.Read(ref _started) != 0 || Volatile.Read(ref _disposed) != 0)
            throw new InvalidOperationException("read_only_binding_state");
        _strictReadOnly = true;
        _boundReadOnlyHandle = handle;
        _boundIdentity = identity;
    }
    internal Task ProcessReadOnlyFixtureFrame(byte[] frame, int length, long previous)
    { if(Volatile.Read(ref _started)!=0)throw new InvalidOperationException("fixture_after_start");_strictReadOnly=true;return ProcessReadBufferChecked(frame,length,previous); }
    internal static void ValidateReadOnlyFrame(int returned, int bufferLength, long previous, long next)
    {
        if (returned < 8 || returned > bufferLength || next < previous)
            throw new InvalidDataException("read_only_frame");
    }


    public UsnMonitor(
        string drive,
        ulong journalId,
        long startUsn,
        UsnIndexer indexer,
        CancellationToken token,
        Action<string>? onReindexRequired = null)
        : this(drive, journalId, startUsn, indexer, token, onReindexRequired, null)
    {
    }

    internal UsnMonitor(string drive, ulong journalId, long startUsn, UsnIndexer indexer,
        CancellationToken token, Action<string>? onReindexRequired, Func<SafeFileHandle, bool>? onVolumeOpened)
    {
        _drive = drive;
        _journalId = journalId;
        _startUsn = startUsn;
        _indexer = indexer;
        _parentToken = token;
        _loopCts = CancellationTokenSource.CreateLinkedTokenSource(token);
        _token = _loopCts.Token;
        _onReindexRequired = onReindexRequired;
        _onVolumeOpened = onVolumeOpened;
    }

    public void Dispose()
    {
        // Idempotent: the PnP removal path disposes the monitor but keeps its registration, so a later stop
        // disposes this instance again (see DriveMonitorRegistration.DisposeMonitor).
        if (Interlocked.Exchange(ref _disposed, 1) != 0)
            return;

        _boundReadOnlyHandle?.Dispose();
        _boundReadOnlyHandle = null;
        _handleState.Dispose();
        // Drain the loop before returning: the caller disposes this drive's LiveIndex next, and a batch
        // applied into a disposed index is the crash MonitorLoopJoin exists to prevent.
        MonitorLoopJoin.Stop(_loop, _loopCts, _drive);
    }

    public void Start()
    {
        if (Volatile.Read(ref _disposed) != 0 || Interlocked.CompareExchange(ref _started,1,0)!=0)
            throw new InvalidOperationException("monitor_already_started_or_disposed");
        _loop = Task.Run(async () =>
                                {
                                    try
                                    {
                                        await MonitorLoop();
                                    }
                                    catch (OperationCanceledException)
                                    {
                                        Logger.Log($"[Monitor] Monitoring on drive {_drive} cancelled successfully.");
                                    }
                                    catch (Exception ex)
                                    {
                                        if (_strictReadOnly) ReadOnlyFailure ??= "unexpected_loop_failure";
                                        Logger.Log($"[Monitor] Critical loop failure on drive {_drive}: {ex}", LogLevel.Error);
                                    }
                                }, _token);
    }

    private async Task MonitorLoop()
    {
        // Isolated injected-byte transport only. The same original parser/apply/gate is used.
        if(_fixtureRead is not null){while(!_token.IsCancellationRequested){var frame=await _fixtureRead(_token);await ProcessReadBufferChecked(frame,frame.Length,_startUsn);}return;}

        Logger.Log($"[Monitor] Started real-time monitoring on drive {_drive} from USN {_startUsn}...");
        var volumePath = $"\\\\.\\{_drive}:";
        var recordVersion = UsnJournalRead.RecordVersion(new DriveInfo(_drive).DriveFormat);
        var handle = _strictReadOnly ? Interlocked.Exchange(ref _boundReadOnlyHandle, null) ?? throw new InvalidOperationException("read_only_handle_missing") : OpenVolume(volumePath);
        try
        {
        if (handle.IsInvalid)
        {
            if (_strictReadOnly) ReadOnlyFailure = "invalid_bound_handle";
            Logger.Log($"[Monitor] Failed to open drive {_drive} handle for monitoring.", LogLevel.Error);
            handle.Dispose();
            return;
        }
        if (Volatile.Read(ref _disposed) != 0)
        {
            handle.Dispose();
            return;
        }
        if (_strictReadOnly && ContinuityFailure(handle) is { } initialFailure)
        { ReadOnlyFailure = initialFailure; handle.Dispose(); return; }
        if (!TrackVolumeHandle(handle))
        { if (_strictReadOnly) ReadOnlyFailure = "handle_tracking_failure"; return; }

        var outBuf = new byte[64 * 1024];
        var consecutiveUnexpectedErrors = 0;

            while (!_token.IsCancellationRequested)
            {
                try
                {
                    if (_strictReadOnly && ContinuityFailure(handle) is { } continuityFailure)
                    { ReadOnlyFailure = continuityFailure; break; }
                    var previousUsn = _startUsn;
                    var success = UsnJournalRead.Read(handle, _startUsn, _journalId, recordVersion, outBuf, out var bytesReturned);

                    if (!success)
                    {
                        var err = Marshal.GetLastWin32Error();
                        _token.ThrowIfCancellationRequested();
                        Logger.Log($"[Monitor] FSCTL_READ_USN_JOURNAL error on drive {_drive}: {err}", LogLevel.Warn);
                        if (_strictReadOnly)
                        {
                            ReadOnlyFailure = err == 1181 ? ContinuityFailure(handle) ?? $"read_error_{err}" : $"read_error_{err}";
                            break;
                        }
                        if (IsJournalReindexError(err))
                        {
                            Logger.Log($"[Monitor] USN journal invalidated on drive {_drive} (error {err}). Stopping monitor for re-index.", LogLevel.Error);
                            _onReindexRequired?.Invoke(_drive);
                            break;
                        }
                        handle = await RecoverVolumeHandle(volumePath, handle, err);
                        if (handle.IsInvalid)
                            break;
                        consecutiveUnexpectedErrors = 0;
                        continue;
                    }

                    consecutiveUnexpectedErrors = 0;
                    await ProcessReadBufferChecked(outBuf, (int)bytesReturned, previousUsn);
                }
                catch (OperationCanceledException)
                {
                    break;
                }
                catch (Exception ex)
                {
                    Logger.Log($"[Monitor] Unexpected error in monitor loop on drive {_drive}: {ex}", LogLevel.Error);
                    if (_strictReadOnly) { ReadOnlyFailure = "parse_or_apply_failure"; break; }
                    await Task.Delay(2000, _token);
                    consecutiveUnexpectedErrors++;
                    if (consecutiveUnexpectedErrors > 10)
                    {
                        Logger.Log($"[Monitor] Too many consecutive unexpected errors on drive {_drive}. Stopping monitor.", LogLevel.Error);
                        // Stopping alone leaves a still-mounted drive with a frozen index nobody
                        // reconciles, and on a drive that is already gone it leaves no waiter for the
                        // re-insertion. Same settle as the reopen give-up below, and off this thread for
                        // the same reason: the re-index may dispose this monitor while the loop unwinds.
                        _ = Task.Run(() => DriveArrivalRecovery.SettleMonitorGiveUp(_indexer, _drive, _parentToken, _onReindexRequired));
                        break;
                    }
                }
            }
        }
        finally
        {
            _handleState.Clear(handle);
            handle.Dispose();
        }

        Logger.Log($"[Monitor] Stopped monitoring on drive {_drive}.");
    }

    private string? ContinuityFailure(SafeFileHandle handle)
    {
        if (_boundIdentity?.Invoke(handle) != true) return "source_identity_changed";
        if (UsnJournalInfo.TryQuery(handle) is not { } observed) return "journal_query_unavailable";
        string? failure = observed.ResumeFailure(_journalId, _startUsn);
        if (failure == null)
        {
            // Keep the on-disk cursor well inside the journal range while leaving
            // cursor-only traffic (including our own output) out of routine saves.
            long earliest = observed.EarliestReadableUsn;
            long reserve = Math.Min((observed.NextUsn - earliest) / 4, 8 * 1024 * 1024);
            Interlocked.Exchange(ref _readOnlyCheckpointFloor, earliest + reserve);
        }
        return failure;
    }

    // Only the explicit snapshot query path uses this bounded gate acquisition.
    internal bool TryRunReadOnlyQuery(Action query, CancellationToken cancel)
    {
        if (!_strictBatchGate.Wait(100, cancel)) return false;
        try { cancel.ThrowIfCancellationRequested(); if(ReadOnlyFailure!=null)throw new InvalidOperationException("observer_failed"); query(); return true; }
        finally { _strictBatchGate.Release(); }
    }

    internal void RunReadOnlyCheckpoint(Action persist)
    {
        _strictBatchGate.Wait();
        try { if(ReadOnlyFailure!=null)throw new InvalidOperationException("observer_failed");persist(); }
        finally { _strictBatchGate.Release(); }
    }
    private async Task ProcessReadBufferChecked(byte[] bytes,int length,long previous)
    {
        int pollDelayMs;
        if(!_strictReadOnly) pollDelayMs=ApplyReadBuffer(bytes,length,previous);
        else
        {
            await _strictMutationGate.WaitAsync(_token);
            try
            {
                await _strictBatchGate.WaitAsync(_token);
                try { pollDelayMs=ApplyReadBuffer(bytes,length,previous); }
                catch(OperationCanceledException) when(_token.IsCancellationRequested){throw;}
                catch { ReadOnlyFailure="parse_or_apply_failure";throw; }
                finally { _strictBatchGate.Release(); }
            }
            finally { _strictMutationGate.Release(); }
        }
        // A frame's validation, mutations and watermark are atomic for query/checkpoint readers.
        // The delay paces the *next read*; it has no protected state and must never own the gate.
        if(pollDelayMs>0)await Task.Delay(pollDelayMs,_token);
    }
    private void LiveIndexForOutputCheck(){Lertaro.Core.IndexV2.LiveIndex live;lock(_indexer.LockObj)live=_indexer._recordIndexes[_drive];_productOutput!.AssertNoReintroducedOutput(live);}
    private int ApplyReadBuffer(byte[] outBuf, int returnedSize, long previousUsn)
    {
        if (_strictReadOnly) ValidateReadOnlyFrame(returnedSize, outBuf.Length, previousUsn, returnedSize >= 8 ? BitConverter.ToInt64(outBuf, 0) : -1);
        if (returnedSize > 8)
        {
            var nextUsn = BitConverter.ToInt64(outBuf, 0);
            var offset = 8;
            var records = new List<ParsedUsnRecord>();
            var failedRecords = 0;

            while (offset < returnedSize)
            {
                if (offset + 4 > returnedSize)
                { if (_strictReadOnly) throw new InvalidDataException("read_only_truncated_record"); break; }

                var recordLen = BitConverter.ToUInt32(outBuf, offset);
                if (recordLen == 0 || offset + recordLen > returnedSize || (_strictReadOnly && recordLen < 8))
                { if (_strictReadOnly) throw new InvalidDataException("read_only_record_length"); break; }

                var recordSpan = new ReadOnlySpan<byte>(outBuf, offset, (int)recordLen);
                try
                {
                    records.Add(UsnRecordParser.ParseRecord(recordSpan));
                }
                catch (Exception ex)
                {
                    failedRecords++;
                    Logger.Log($"[Monitor] Record parse error during monitoring on {_drive}: {ex}", LogLevel.Error);
                }

                offset += (int)recordLen;
            }

            // Advance the watermark only after a successful apply. If ApplyUsnRecords throws, keep the
            // old _startUsn so the next read replays this batch instead of dropping it forever. A false
            // return (this drive's LiveIndex was gone) still moves _startUsn on, because replaying a batch
            // nothing can accept would wedge this loop, but ApplyUsnRecords pins the drive's DURABLE
            // watermark in that case, so the next cold start replays it from the cache file instead.
            if (_strictReadOnly && failedRecords != 0) throw new InvalidDataException("read_only_parse_failure");
            bool onlyExcluded=false;
            if(_productOutput!=null&&records.Count>0){records=_productOutput.Filter(records);onlyExcluded=records.Count==0;}
            if(onlyExcluded)_indexer.AdvanceJournalWatermark(_drive,_journalId,nextUsn);
            if (records.Count > 0)
            {
                var applied = _indexer.ApplyUsnRecords(_drive, records);
                if(_productOutput!=null&&records.Any(r=>(r.Reason&Win32Api.USN_REASON_HARD_LINK_CHANGE)!=0)){LiveIndexForOutputCheck();}

                if (_strictReadOnly && !applied) throw new InvalidDataException("read_only_apply_failure");
                if (applied) _indexer.AdvanceJournalWatermark(_drive, _journalId, nextUsn);
            }

            if (failedRecords > 0)
            {
                // Partial apply: the watermark must advance past the unreadable records (they would
                // fail deterministically on replay and wedge the monitor on the same batch), so whatever
                // changes they described are lost to the incremental index. Queue a rebuild so a full
                // scan recovers them -- rare enough (the parser handles every shipped USN record version)
                // that the rebuild cost is the right trade-off for silent gaps. This is checked for the
                // whole batch, not only when at least one record parsed: a batch where every record was
                // unreadable used to take the "nothing to apply" path below, advance the watermark past
                // all of them, and queue nothing -- the exact silent gap the rebuild exists to recover.
                Logger.Log($"[Monitor] {failedRecords} unreadable record(s) on {_drive}; queuing a rebuild to recover the skipped changes.", LogLevel.Error);
                _onReindexRequired?.Invoke(_drive);
            }

            _startUsn = nextUsn;

            return _startUsn == previousUsn ? 1000 : records.Count == 0 && !_strictReadOnly ? 200 : 0;
        }

        if (returnedSize == 8)
        {
            long nextUsn = BitConverter.ToInt64(outBuf, 0);
            if (_strictReadOnly && nextUsn > previousUsn)
            {
                _indexer.AdvanceJournalWatermark(_drive, _journalId, nextUsn);
                Interlocked.Exchange(ref _startUsn, nextUsn);
                return 0;
            }
            _startUsn = nextUsn;
        }

        return 500;
    }
    // Share deletion, but still close on QUERYREMOVE: sharing flags do not replace releasing a device.
    private static SafeFileHandle OpenVolume(string volumePath) => Win32Api.CreateFileW(
        volumePath,
        Win32Api.GENERIC_READ,
        Win32Api.FILE_SHARE_READ | Win32Api.FILE_SHARE_WRITE | Win32Api.FILE_SHARE_DELETE,
        IntPtr.Zero,
        Win32Api.OPEN_EXISTING,
        0,
        IntPtr.Zero);

    private async Task<SafeFileHandle> RecoverVolumeHandle(string volumePath, SafeFileHandle oldHandle, int lastError)
    {
        oldHandle.Dispose();
        _handleState.Clear(oldHandle);

        if (!IsRecoverableVolumeError(lastError))
        {
            Logger.Log($"[Monitor] Non-recoverable USN journal error on drive {_drive}: {lastError}. Stopping monitor.", LogLevel.Error);
            return new SafeFileHandle(IntPtr.Zero, ownsHandle: true);
        }

        for (var attempt = 1; attempt <= 30 && !_token.IsCancellationRequested; attempt++)
        {
            await Task.Delay(2000, _token);
            var handle = OpenVolume(volumePath);
            if (handle.IsInvalid)
            {
                handle.Dispose();
                if (attempt == 1 || attempt % 5 == 0)
                    Logger.Log($"[Monitor] Drive {_drive} not ready; reopen attempt {attempt}/30.", LogLevel.Warn);
                continue;
            }

            // Disposed while this thread slept: UsnMonitorHandleState.Dispose has already run, so a handle set
            // now has no owner left to close it and survives until the process exits.
            if (Volatile.Read(ref _disposed) != 0)
            {
                handle.Dispose();
                return new SafeFileHandle(IntPtr.Zero, ownsHandle: true);
            }

            if (!TrackVolumeHandle(handle))
                return new SafeFileHandle(IntPtr.Zero, ownsHandle: true);

            var journal = UsnJournalInfo.TryQuery(handle);
            if (journal is { } info && info.JournalId == _journalId)
            {
                // FirstUsn, not LowestValidUsn: the latter is 0 on a live NTFS journal, so this check used
                // to pass for every already-wrapped position and the next read answered 1181 instead.
                if (!info.Contains(_startUsn))
                {
                    handle.Dispose();
                    _handleState.Clear(handle);
                    Logger.Log($"[Monitor] USN {_startUsn} on drive {_drive} is outside journal range {info.FirstUsn}..{info.NextUsn}. Stopping monitor for re-index.", LogLevel.Error);
                    _onReindexRequired?.Invoke(_drive);
                    return new SafeFileHandle(IntPtr.Zero, ownsHandle: true);
                }

                Logger.Log($"[Monitor] Reopened drive {_drive}; resuming from USN {_startUsn}.");
                return handle;
            }

            handle.Dispose();
            _handleState.Clear(handle);
            if (journal.HasValue)
            {
                Logger.Log($"[Monitor] Journal ID changed on drive {_drive}. Stopping monitor for re-index.", LogLevel.Error);
                _onReindexRequired?.Invoke(_drive);
                return new SafeFileHandle(IntPtr.Zero, ownsHandle: true);
            }
        }

        Logger.Log($"[Monitor] Drive {_drive} did not recover after reopen attempts. Stopping monitor.", LogLevel.Error);
        // Stopping alone leaves the drive with a frozen index nobody reconciles -- see DriveArrivalRecovery.
        // Off this thread because the re-index it may ask for disposes this monitor, and MonitorLoopJoin
        // would otherwise wait on the very loop task it is called from.
        _ = Task.Run(() => DriveArrivalRecovery.SettleMonitorGiveUp(_indexer, _drive, _parentToken, _onReindexRequired));
        return new SafeFileHandle(IntPtr.Zero, ownsHandle: true);
    }

    private static bool IsRecoverableVolumeError(int err) =>
        err is Win32Api.ERROR_NOT_READY or Win32Api.ERROR_INVALID_HANDLE or Win32Api.ERROR_DEVICE_NOT_CONNECTED;
    private static bool IsJournalReindexError(int err) =>
        err is Win32Api.ERROR_JOURNAL_DELETE_IN_PROGRESS or Win32Api.ERROR_JOURNAL_NOT_ACTIVE or Win32Api.ERROR_JOURNAL_ENTRY_DELETED;

    internal bool TrackVolumeHandle(SafeFileHandle handle)
    {
        if (!_handleState.TrySet(handle))
            return false;
        if (_onVolumeOpened == null || _onVolumeOpened(handle))
            return true;

        _handleState.Clear(handle);
        handle.Dispose();
        Logger.Log($"[Monitor] Drive {_drive}: stopping because removal notification could not be attached to the current handle.", LogLevel.Error);
        return false;
    }
}
