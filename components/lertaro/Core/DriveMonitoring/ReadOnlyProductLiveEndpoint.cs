// Include in the isolated Core successor build, not the static release graph.
using System.Buffers.Binary;
using System.IO.Pipes;
using System.Security.Cryptography;
using System.Text.Json;
using Lertaro.Core.DriveMonitoring;
using Lertaro.Core.IndexV2.Search;
using Lertaro.Core.Wire;
using FilesMate.Lertaro.ProductContract;
namespace Lertaro.Core;

internal sealed class ReadOnlyProductLiveEndpoint : IAsyncDisposable
{
    readonly bool compoundCheckpointV2,allowAggregateTelemetry;readonly ProductFactoryMetrics? metrics;
    readonly OrdinaryPipeVisibility caller;
    readonly OrdinaryPipeVisibility? visible;
    readonly string queryPipe,controlPipe,sid,sourceId,scope;
    readonly byte[] nonce;readonly ulong incarnation;readonly MetadataVisibilityMode mode;
    readonly Func<OrdinaryPipeVisibility.OrdinaryWriter,CancellationToken,Action<string>,Task<ReadOnlyApplicationSession>> factory;
    readonly object lifecycle=new();readonly CancellationTokenSource ioStop=new(),workStop=new();
    readonly Task queryLoop,controlLoop,parentWatch,transportWatch;
    readonly TaskCompletionSource closed=new(TaskCreationOptions.RunContinuationsAsynchronously);
    Task<ReadOnlyApplicationSession>? starting;Task? closing,disposing;
    ReadOnlyApplicationSession? session;OrdinaryPipeVisibility.OrdinaryWriter? writer;
    sealed record FailureDetails(string Code,string Stage,int? Os);
    string phase="connected";FailureDetails? failure;Exception? transportFailure;long lastRevision=-1;volatile bool stopRequested;
    void Fail(string code,string stage,int? os=null)=>Volatile.Write(ref failure,new(code,stage,os));
    internal Task Completion=>closed.Task;
    internal string? FailureCode=>Volatile.Read(ref failure)?.Code??(Volatile.Read(ref session)?.Failure is string f?f switch{"checkpoint_failure" or "final_checkpoint_failure" or "memory_allocation_failed"=>f,_=>"source_session_failed"}:null);
    internal int? FailureOsCode=>Volatile.Read(ref failure)?.Os;
    internal string Phase=>Volatile.Read(ref phase);
    // All parameters are a trusted, explicitly authorized application launch. A
    // SourceRecord or request cannot select scope, mode, endpoints, PID or factory.
    internal ReadOnlyProductLiveEndpoint(string queryPipe,string controlPipe,string sid,string sourceId,
        string scope,Guid sessionNonce,ulong incarnation,MetadataVisibilityMode mode,
        OrdinaryPipeVisibility caller,OrdinaryPipeVisibility? visible,Task parentEnded,
        Func<OrdinaryPipeVisibility.OrdinaryWriter,CancellationToken,Action<string>,Task<ReadOnlyApplicationSession>> factory,bool compoundCheckpointV2=false,ProductFactoryMetrics? metrics=null,bool allowAggregateTelemetry=false)
    {
        if(queryPipe==controlPipe||sessionNonce==Guid.Empty||incarnation==0||!Guid.TryParseExact(sourceId,"N",out _)||
           !Enum.IsDefined(mode)||(mode==MetadataVisibilityMode.OrdinaryVisible&&visible==null))throw new ArgumentException("launch_capability");
        this.queryPipe=queryPipe;this.controlPipe=controlPipe;this.sid=sid;this.sourceId=sourceId;
        this.scope=CanonicalScope(scope);nonce=sessionNonce.ToByteArray();this.incarnation=incarnation;
        this.allowAggregateTelemetry=allowAggregateTelemetry;this.metrics=metrics;this.compoundCheckpointV2=compoundCheckpointV2;this.mode=mode;this.caller=caller;this.visible=visible;this.factory=factory;
        var initialized=new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        queryLoop=Serve(false);controlLoop=Serve(true);parentWatch=WatchParent(parentEnded,initialized.Task);transportWatch=WatchTransport(initialized.Task);initialized.SetResult();
    }
    void SetPhase(string value)
    {if(value is not ("verifying" or "building" or "persisting" or "restoring" or "catching_up" or "observing"))throw new InvalidOperationException("unknown_phase");lock(lifecycle){if(!stopRequested)Volatile.Write(ref phase,value);}}
    void Start(NamedPipeServerStream pipe)
    {
        lock(lifecycle){if(starting!=null||stopRequested)return;
            writer=caller.CaptureOrdinaryWriter(pipe);Volatile.Write(ref phase,"verifying");var lease=writer;
            starting=Task.Run(async()=>{
                try{var ready=await factory(lease,workStop.Token,SetPhase).ConfigureAwait(false);
                    if(compoundCheckpointV2!=(ready.RestoredCompound!=null)){await ready.DisposeAsync();throw new InvalidDataException("compound_mode_mismatch");}
                    Volatile.Write(ref session,ready);lock(lifecycle){if(!stopRequested)Volatile.Write(ref phase,ready.IsQueryAvailable?"observing":"needs_attention");}return ready;}
                catch(OperationCanceledException){Fail("startup_cancelled",Phase);lock(lifecycle){if(!stopRequested)Volatile.Write(ref phase,"needs_attention");}throw;}
                catch(ProductSourceStartException e){Fail(e.Code,e.Stage,e.OsCode);lock(lifecycle){if(!stopRequested)Volatile.Write(ref phase,"needs_attention");}throw;}
                catch{Fail("upstream_failure",Phase);lock(lifecycle){if(!stopRequested)Volatile.Write(ref phase,"needs_attention");}throw;}
            });
        }
    }
    internal Task BeginStop()
    {lock(lifecycle){if(closing!=null)return closing;stopRequested=true;Volatile.Write(ref phase,"closing_pending");
        return closing=Task.Run(async()=>{try{workStop.Cancel();}catch{Fail("cancel_signal_failed","closing");}await CloseCore().ConfigureAwait(false);});}}
    async Task CloseCore()
    {
        try{
            if(starting!=null)try{await starting.ConfigureAwait(false);}
                catch(ProductSourceStartException e)when(e.Code=="resource_close_failure"){Fail(e.Code,e.Stage,e.OsCode);return;}
                catch{/* Factory must join partial resources before other failures. */}
            var active=Volatile.Read(ref session);if(active!=null){await active.DisposeAsync();if(active.State!="closed")return;}
            writer?.Dispose();Volatile.Write(ref phase,"closed");closed.TrySetResult();
        }catch{Fail("close_failed","closing");/* Not Closed: retain lifetime evidence. */}
    }
    async Task WatchParent(Task ended,Task initialized)
    {await initialized;if(await Task.WhenAny(ended,closed.Task)==closed.Task)return;try{await ended;}catch{/* Lost authority closes too. */}await BeginStop();}
    internal void RequireConnectedTransport(){if(queryLoop.IsCompleted||controlLoop.IsCompleted||stopRequested)throw new InvalidOperationException("transport_unavailable");}
    async Task WatchTransport(Task initialized)
    {await initialized;var finished=await Task.WhenAny(closed.Task,queryLoop,controlLoop);if(finished==closed.Task)return;try{await finished;}catch(Exception e){Volatile.Write(ref transportFailure,e);/* Never expose exception messages or paths. */}Fail("transport_ended","transport",transportFailure is UnauthorizedAccessException?5:null);await BeginStop();}
    async Task Serve(bool control)
    {
        while(!ioStop.IsCancellationRequested){
            using var pipe=SameUserPipeEndpoint.Create(control?controlPipe:queryPipe,sid);
            try{
                await pipe.WaitForConnectionAsync(ioStop.Token);
                using var budget=CancellationTokenSource.CreateLinkedTokenSource(ioStop.Token);budget.CancelAfter(TimeSpan.FromSeconds(5));var ct=budget.Token;
                var h=new byte[49];await pipe.ReadExactlyAsync(h,ct);
                if(!h.AsSpan(0,4).SequenceEqual("LQL1"u8)||!CryptographicOperations.FixedTimeEquals(h.AsSpan(4,16),nonce)||BinaryPrimitives.ReadUInt64LittleEndian(h.AsSpan(20))!=incarnation)continue;
                long queryGeneration=BinaryPrimitives.ReadInt64LittleEndian(h.AsSpan(28));long expected=BinaryPrimitives.ReadInt64LittleEndian(h.AsSpan(36));
                int size=BinaryPrimitives.ReadInt32LittleEndian(h.AsSpan(44));byte command=h[48];if(size<0||size>65536||queryGeneration<0)continue;
                var bytes=new byte[size];await pipe.ReadExactlyAsync(bytes,ct);caller.AuthenticateRequest(pipe);
                if(control){
                    if(size!=0||command is not (1 or 2 or 3 or 4)){await Reply(2,-1,null);continue;}
                    // 1=Status, 2=Start once, 3=Stop, 4=Cancel startup/source. Never page-close.
                    if(command==2)Start(pipe);if(command is 3 or 4)_=BeginStop();
                    await Reply(0,Interlocked.Read(ref lastRevision),Status());continue;
                }
                if(command is not (0 or 5)||size<13){await Reply(2,-1,null);continue;}
                if(BinaryPrimitives.ReadInt32LittleEndian(bytes)!=0x51504c53||BinaryPrimitives.ReadInt32LittleEndian(bytes.AsSpan(4))!=12||BinaryPrimitives.ReadInt32LittleEndian(bytes.AsSpan(8))!=size-12||(bytes[12]!=(byte)SearchRequestId.Search&&bytes[12]!=(byte)SearchRequestId.ProductBoundSearchDir)){await Reply(2,-1,null);continue;}
                using var input=new MemoryStream(bytes);var request=await SearchRequestBinarySerializer.ReadSearchRequestAsync(input,ct);
                if(input.Position!=input.Length||(request.Id!=SearchRequestId.Search&&request.Id!=SearchRequestId.ProductBoundSearchDir)||request.Limit<1||request.Limit>1000||request.AppLimit!=0||request.Query is not {Length:>0 and <=256}||!ProductFilenameQuery.TryParse(request.Query,out var filenameQuery)||request.OrFirstPrecedence||(int)request.Category!=0||request.DisabledAliasComponents?.Count>0||!string.IsNullOrEmpty(request.FileNameFilter)){await Reply(2,-1,null);continue;}
                var active=Volatile.Read(ref session);if(stopRequested||active==null||!active.IsQueryAvailable){await Reply(3,-1,null);continue;}
                bool scoped=request.Id==SearchRequestId.ProductBoundSearchDir;
                if(scoped&&(!ProductFilenameQuery.ValidScopePath(request.DirectoryFilter)||!InScope(request.DirectoryFilter!)||(mode==MetadataVisibilityMode.OrdinaryVisible&&!visible!.FilterPaths(pipe,new[]{request.DirectoryFilter!}).Contains(request.DirectoryFilter!,StringComparer.OrdinalIgnoreCase)))){await Reply(5,-1,null);continue;}
                bool resolved=true;long revision=-1;byte[] body;try{body=active.QueryBuffer(live=>{
                    revision=live.Revision;Interlocked.Exchange(ref lastRevision,revision);if((command==0||scoped)&&revision!=expected)return Array.Empty<byte>();
                    var rows=new List<SearchResult>();SearchContext.FuzzyMatchEnabled=!request.ExactMatch;
                    if(scoped){resolved=filenameQuery.SearchInDirectory(live,request.DirectoryFilter!,request.DirectoryVolume,request.DirectoryObject,request.Limit,rows.Add,ct);if(!resolved)return Array.Empty<byte>();}else filenameQuery.Search(live,request.Limit,rows.Add,ct);
                    rows.RemoveAll(r=>!InScope(r.Path));
                    if(mode==MetadataVisibilityMode.OrdinaryVisible){var names=visible!.FilterPaths(pipe,rows.Select(r=>r.Path).ToArray()).ToHashSet(StringComparer.OrdinalIgnoreCase);rows.RemoveAll(r=>!names.Contains(r.Path));}
                    using var output=new MemoryStream();SearchResponseBinarySerializer.WriteHeaderAsync(output,ct).GetAwaiter().GetResult();
                    foreach(var row in rows){SearchResponseBinarySerializer.WriteFileResultAsync(output,row,ct).GetAwaiter().GetResult();if(output.Length>16*1024*1024)throw new InvalidDataException("response_budget");}
                    SearchResponseBinarySerializer.WriteEndAsync(output,ct).GetAwaiter().GetResult();return output.ToArray();
                },command==5?ct:null);}
                catch(ReadOnlySingleSourceOwner.QueryBusyException){
                    caller.AuthenticateRequest(pipe);
                    bool healthy=!stopRequested&&ReferenceEquals(active,Volatile.Read(ref session))&&active.IsQueryAvailable;
                    await Reply(healthy?4:3,-1,null);continue;
                }
                if(scoped&&revision!=expected){await Reply(1,revision,null);continue;}
                if(!resolved){caller.AuthenticateRequest(pipe);await Reply(5,revision,null);continue;}
                if(command==5){
                    // Explicit coherent point-in-time snapshot, not a claim of latest state.
                    // The original batch gate already protected revision and all result bytes.
                    caller.AuthenticateRequest(pipe);
                    if(stopRequested||!ReferenceEquals(active,Volatile.Read(ref session))||!active.IsQueryAvailable){await Reply(3,-1,null);continue;}
                    // Never hold the USN/compaction gate during network writes.
                    await Reply(0,revision,body);continue;
                }
                if(revision!=expected){await Reply(1,revision,null);continue;}
                active.QueryBuffer(live=>{caller.AuthenticateRequest(pipe);if(stopRequested||live.Revision!=revision)Reply(1,live.Revision,null).GetAwaiter().GetResult();else Reply(0,revision,body).GetAwaiter().GetResult();return Array.Empty<byte>();});
                async Task Reply(int status,long revision,byte[]? body){var reply=new byte[36];"LQR1"u8.CopyTo(reply);BinaryPrimitives.WriteUInt64LittleEndian(reply.AsSpan(4),incarnation);BinaryPrimitives.WriteInt64LittleEndian(reply.AsSpan(12),queryGeneration);BinaryPrimitives.WriteInt32LittleEndian(reply.AsSpan(20),status);BinaryPrimitives.WriteInt64LittleEndian(reply.AsSpan(24),revision);BinaryPrimitives.WriteInt32LittleEndian(reply.AsSpan(32),body?.Length??0);await pipe.WriteAsync(reply,ct);if(body!=null)await pipe.WriteAsync(body,ct);await pipe.FlushAsync(ct);}
            }catch(OperationCanceledException)when(ioStop.IsCancellationRequested){break;}
            catch(Exception e)when(e is IOException or UnauthorizedAccessException or OperationCanceledException or InvalidDataException or InvalidOperationException or ArgumentException or IndexOutOfRangeException){/* Connection refused; no paths or false empty-success response. */}
        }
    }
    internal static bool CountsAuthorized(MetadataVisibilityMode mode,bool explicitCounts)=>mode==MetadataVisibilityMode.ExplicitOwnerAuthorizedMetadata||explicitCounts;
    internal static string CountScope(MetadataVisibilityMode mode,bool explicitCounts)=>mode==MetadataVisibilityMode.ExplicitOwnerAuthorizedMetadata?"owner_authorized_volume":explicitCounts?"ordinary_visible_authorized_counts":"ordinary_visible_unaggregated";
    byte[] Status(){var active=Volatile.Read(ref session);
 // Aggregate metadata is privileged too. Do not leak whole-volume totals in ordinary-visible mode.
 bool totalsAuthorized=CountsAuthorized(mode,allowAggregateTelemetry);
 var counts=totalsAuthorized&&!stopRequested?active?.TryCounts():null;
 var scan=totalsAuthorized?metrics?.Scan:null;
 long? loadedBytes=mode==MetadataVisibilityMode.ExplicitOwnerAuthorizedMetadata&&metrics!=null&&Interlocked.Read(ref metrics.IndexBytes)>=0?Interlocked.Read(ref metrics.IndexBytes):null;
var published=active?.Published;var maintenance=active?.Maintenance;var error=Volatile.Read(ref failure);bool available=!stopRequested&&active?.IsQueryAvailable==true;string current=!stopRequested&&active!=null?(active.IsQueryAvailable?active.State:"needs_attention"):Phase;var catchUp=current=="catching_up"?metrics?.CatchUp:null;return JsonSerializer.SerializeToUtf8Bytes(new{source_id=sourceId,incarnation,phase=current,sync_progress_percent=catchUp?.Percent,sync_idle_ms=catchUp?.IdleMs,managed_memory_budget_bytes=totalsAuthorized?metrics?.ManagedBudget:null,peak_managed_heap_sample_bytes=totalsAuthorized?metrics?.ManagedPeakSample:null,last_post_gc_heap_bytes=totalsAuthorized?metrics?.LastPostGC:null,operation_elapsed_ms=metrics?.OperationElapsedMs,scan_heartbeat_age_ms=metrics?.ScanHeartbeatAgeMs,telemetry_scope=CountScope(mode,allowAggregateTelemetry),indexed_files=counts?.Files,indexed_directories=counts?.Dirs,scanned_files=scan?.Files,scanned_directories=scan?.Directories,loaded_index_bytes=loadedBytes,published_snapshot_bytes=totalsAuthorized?published?.SnapshotBytes:null,compound_checkpoint_v2=true,checkpoint_mode=compoundCheckpointV2?"base_delta_v2":"snapshot_v1",compound_binding=available&&compoundCheckpointV2&&active?.RestoredCompound is {} restored?CompoundProtocolBinding.From(restored):null,failure=active?.Failure??error?.Code??"",failure_stage=error?.Stage??(active?.Failure!=null?"observing":null),os_code=error?.Os,connected=true,ready=available,continuous_observer=available,verified_previous_fallback=active?.VerifiedPreviousFallback??false,restored_generation=active?.RestoredGeneration,restored_applied_usn=active?.RestoredAppliedUsn,current_live_revision=available?active?.CurrentLiveRevision:null,live_revision_last_sample=Interlocked.Read(ref lastRevision),persisted_cursor=published?.Cursor,published_source_record_path=published?.SourceRecordPath,persisted_generation=published?.SourceGeneration,retirement_state=maintenance?.Result.State,retirement_for_generation=maintenance?.PublishedGeneration,retirement_generation=maintenance?.Result.Generation,retirement_pending=maintenance?.Result.Pending,visibility_mode=mode.ToString()});}
    static string CanonicalScope(string path){if(path.Length<3||!char.IsAsciiLetter(path[0])||path[1]!=':'||path[2]!='\\'||path.AsSpan(2).IndexOf(':')>=0||!Path.GetFullPath(path).Equals(path,StringComparison.OrdinalIgnoreCase))throw new ArgumentException("scope_invalid");return path.TrimEnd('\\');}
    bool InScope(string path){try{var full=CanonicalScope(path);return full.Equals(scope,StringComparison.OrdinalIgnoreCase)||full.StartsWith(scope+"\\",StringComparison.OrdinalIgnoreCase);}catch(ArgumentException){return false;}}
    public ValueTask DisposeAsync(){lock(lifecycle)return new ValueTask(disposing??=DisposeCore());}
    internal static bool OnlyObservedTransportFailure(Exception? known,IEnumerable<Exception> failures){var errors=failures.ToArray();return known!=null&&errors.Length>0&&errors.All(e=>ReferenceEquals(e,known));}
    async Task DisposeCore(){await BeginStop();if(Phase!="closed")return;ioStop.Cancel();var all=Task.WhenAll(queryLoop,controlLoop,parentWatch,transportWatch);try{await all;}catch(OperationCanceledException){}catch(Exception)when(OnlyObservedTransportFailure(Volatile.Read(ref transportFailure),all.Exception?.Flatten().InnerExceptions??Enumerable.Empty<Exception>())){/* Observed listener failure remains in typed status; not a cleanup failure. */}finally{workStop.Dispose();ioStop.Dispose();}}
}












