using System.ComponentModel;
using System.Diagnostics;
using System.Security.Cryptography;
using Lertaro.Core.Indexer.Usn;
using Lertaro.Core.Indexer.Mft;
using Lertaro.Core.IndexV2;
using Lertaro.Core.IndexV2.Persistence;
using Microsoft.Win32.SafeHandles;
namespace Lertaro.Core.DriveMonitoring;

internal sealed class ProductFactoryMetrics {
 internal long ScanMs=-1,WriteMs=-1,ColdOpenMs=-1,IndexBytes=-1,CpuMs=-1,PeakWorkingSetBytes=-1;
 internal string Stage="verifying";
 long budgetBytes=-1,highestSample=-1,lastPostGC=-1;
 internal long? ManagedBudget=>Read(ref budgetBytes);internal long? ManagedPeakSample=>Read(ref highestSample);internal long? LastPostGC=>Read(ref lastPostGC);
 static long? Read(ref long value){long n=Interlocked.Read(ref value);return n<0?null:n;}
 internal void StartScanBudget(long limit)=>Interlocked.Exchange(ref budgetBytes,limit);
 // Single scan lane. A transient dead chunk/string is not evidence the retained index exceeds the admission.
 internal void CheckScanBudget(long limit,Func<bool,long> sample){long current=sample(false);if(current>Interlocked.Read(ref highestSample))Interlocked.Exchange(ref highestSample,current);
 if(current<=limit)return;long retained=sample(true);Interlocked.Exchange(ref lastPostGC,retained);if(retained>Interlocked.Read(ref highestSample))Interlocked.Exchange(ref highestSample,retained);
 if(retained>limit)throw new InvalidDataException("memory_budget_exceeded");}
 internal sealed record ScanObservation(int Files,int Directories);
 long operationStarted=-1,scanHeartbeat=-1;
 internal void BeginOperation()=>Interlocked.CompareExchange(ref operationStarted,Stopwatch.GetTimestamp(),-1);
 static long? Age(long stamp)=>stamp<0?null:Math.Max(0L,(long)Stopwatch.GetElapsedTime(stamp).TotalMilliseconds);
 internal long? OperationElapsedMs=>Age(Interlocked.Read(ref operationStarted));
 internal long? ScanHeartbeatAgeMs=>Age(Interlocked.Read(ref scanHeartbeat));
 ScanObservation? scan;
 internal ScanObservation? Scan=>Volatile.Read(ref scan);
 internal void ReportScan(int files,int directories){if(files<0||directories<0)throw new ArgumentOutOfRangeException();Volatile.Write(ref scan,new(files,directories));Interlocked.Exchange(ref scanHeartbeat,Stopwatch.GetTimestamp());}
 internal sealed record CatchUpObservation(int Percent,long LastAdvance){internal long IdleMs=>Age(LastAdvance)??0;}
 CatchUpObservation? catchUp;
 internal CatchUpObservation? CatchUp=>Volatile.Read(ref catchUp);
 internal void ReportCatchUp(long start,long target,long cursor,long lastAdvance){
     int percent=target<=start?100:(int)(100.0*Math.Clamp(cursor-start,0,target-start)/(target-start));
     Volatile.Write(ref catchUp,new(percent,lastAdvance));
 }
}
// Authenticated bootstrap selects this path/intent. Never accepted as a search command.
internal sealed record ProductAuthorizedSource(string SourceId,string Root,string VolumeGuid,uint Serial32,ulong Serial64,UInt128 RootId,string UserHash);
internal sealed record ProductSourceLaunch(string? RecordPath,bool ExplicitRebuild,ProductOutputBinding Output,long MemoryBudgetBytes,ProductAuthorizedSource AuthorizedSource,bool OwnedCommit=false,bool AllowVerifiedPrevious=false,long? SnapshotWriteBudgetBytes=null,long? VolumeFreeReserveBytes=null,bool CompoundCheckpointV2=false,ProductSelectedOutput? SelectedOutput=null,bool AllowAggregateTelemetry=false);
internal static class ProductLiveSourceFactory {
 sealed class Lifetime:IDisposable,ICommittedOwnerLifetime{readonly List<IDisposable> items=new();readonly string output;bool unknown;internal Lifetime(string output){this.output=output;}internal T Add<T>(T item)where T:IDisposable{items.Add(item);return item;}public void ConfirmOwnerClosed(){foreach(var reader in items.OfType<ICommittedOwnerLifetime>())reader.ConfirmOwnerClosed();}public void RetainUnknown(){if(unknown)return;unknown=true;ProductRetirementSafety.RetainUnknown(output,this);}public void Dispose(){if(unknown)return;try{for(int n=items.Count-1;n>=0;n--)items[n].Dispose();items.Clear();}catch{RetainUnknown();throw;}}}
 internal static Task<ReadOnlyApplicationSession> OpenAsync(ProductSourceLaunch launch,Action<Action> ordinaryRun,Task parentEnded,CancellationToken cancel,Action<string> phase,ProductFactoryMetrics metrics,Action<int> exitBeforeReady)=>OpenCoreAsync(launch,ordinaryRun,parentEnded,cancel,phase,metrics,ProductVolumeAccess.OpenNative,retainOutputLease:true,exitBeforeReady:exitBeforeReady);
 // Test assembly only: never selected through request data or launch configuration.
 internal static Task<ReadOnlyApplicationSession> OpenInjectedAsync(ProductSourceLaunch launch,Action<Action> ordinaryRun,Task parentEnded,CancellationToken cancel,Action<string> phase,ProductFactoryMetrics metrics,Func<string,ProductVolumeAccess> open,TimeSpan? stallLimit=null,Action<int>? exitBeforeReady=null,TimeSpan? closeLimit=null)=>OpenCoreAsync(launch,ordinaryRun,parentEnded,cancel,phase,metrics,open,stallLimit:stallLimit,exitBeforeReady:exitBeforeReady,closeLimit:closeLimit);
 static async Task<ReadOnlyApplicationSession> OpenCoreAsync(ProductSourceLaunch launch,Action<Action> ordinaryRun,Task parentEnded,CancellationToken cancel,Action<string> phase,ProductFactoryMetrics metrics,Func<string,ProductVolumeAccess> openVolume,bool retainOutputLease=false,TimeSpan? stallLimit=null,Action<int>? exitBeforeReady=null,TimeSpan? closeLimit=null){
 if(launch.SelectedOutput is {} selected){var originalOrdinary=ordinaryRun;ordinaryRun=action=>originalOrdinary(()=>{using var scope=selected.Enter();action();});}
 // Caller runs this on the one background source lane, never control/GUI dispatch.
 var lifetime=new Lifetime(launch.Output.Path);UsnIndexer? indexer=null;UsnMonitor? monitor=null;ProductVolumeAccess? volume=null;ReadOnlySingleSourceOwner? owner=null;bool transferred=false;int? stalledExit=null;
 var process=Process.GetCurrentProcess();var cpu=process.TotalProcessorTime;var timer=Stopwatch.StartNew();
 try{
 // First lifetime item is released last, only after all owner/native writes actually close.
 if(retainOutputLease&&launch.SelectedOutput!=null)lifetime.Add(ProductOutputVolumeLease.Open(launch.Output.Serial64));
 metrics.BeginOperation();cancel.ThrowIfCancellationRequested();phase("verifying");ProductSourceRecord? record=null;ProductOutputCapability? output=null;ProductCommittedReader? committedReader=null;ProductCompoundReader? compoundReader=null;ProductCompoundCheckpointWriter? compoundWriter=null;ProductDeltaOutput? deltaOutput=null;
 if(launch.CompoundCheckpointV2){if(launch.RecordPath==null||launch.ExplicitRebuild)throw new InvalidDataException("compound_requires_existing_seed");if(launch.SnapshotWriteBudgetBytes is not >0||launch.VolumeFreeReserveBytes is not >=0)throw new InvalidDataException("compound_budget_required");ordinaryRun(()=>{using var authority=ProductCommitNamespace.PinFile(launch.RecordPath);record=launch.OwnedCommit?ProductSourceRecord.LoadCompatible(authority).Baseline:ProductSourceRecord.LoadVerifiedStream(authority);});}
 else if(launch.RecordPath==null){if(!launch.ExplicitRebuild)throw new InvalidDataException("initial_build_requires_explicit_intent");var a=launch.AuthorizedSource;record=new(a.SourceId,Guid.NewGuid().ToString("N"),a.Root,a.VolumeGuid,a.Serial32,a.RootId,"","",0,0);}
 else if(launch.OwnedCommit){if(launch.ExplicitRebuild)throw new InvalidDataException("commit_rebuild_requires_explicit_legacy_selection");ordinaryRun(()=>{committedReader=lifetime.Add(ProductCommitResolver.Open(launch.RecordPath,true,launch.AllowVerifiedPrevious,cancel));record=committedReader.Record;});}
 else ordinaryRun(()=>{lifetime.Add(new ProductNamespace.Pins(launch.RecordPath,false));record=ProductSourceRecord.Load(launch.RecordPath);});var r=record!;VerifyAuthorization(r,launch.AuthorizedSource);
 ProductOutputExclusion? exclusion=null;
 if(!StringComparer.OrdinalIgnoreCase.Equals(r.Root,Path.GetPathRoot(r.Root))||r.Root.Length!=3)throw new InvalidDataException("whole_volume_source_required");
 ProductNamespace.Pins? rootPins=null;ProductFileIdentity root=default;
 ordinaryRun(()=>{rootPins=lifetime.Add(new ProductNamespace.Pins(r.Root,true));root=ProductNamespace.Identity(rootPins.Leaf,true);if(root.Serial64!=launch.AuthorizedSource.Serial64)throw new InvalidDataException("source_authorization_mismatch");r.CheckFresh();});
 if(launch.SelectedOutput is {IsContainer:true} container&&container.Serial64==root.Serial64){if(container.Id==root.Id)throw new InvalidDataException("output_equals_source");exclusion=new ProductOutputExclusion(container.Id,nested:true);ordinaryRun(()=>exclusion.SeedKnownDirectories(container.CaptureDirectoryTopology(cancel)));}
 else if(launch.Output.Serial64==root.Serial64){if(launch.Output.FileId==root.Id)throw new InvalidDataException("output_equals_source");exclusion=new ProductOutputExclusion(launch.Output.FileId);}
 cancel.ThrowIfCancellationRequested();
 if(launch.CompoundCheckpointV2){deltaOutput=lifetime.Add(ProductDeltaOutput.Bind(launch.Output,ordinaryRun,launch.SnapshotWriteBudgetBytes!.Value,launch.VolumeFreeReserveBytes!.Value,launch.AuthorizedSource.SourceId));output=deltaOutput.Capability;}
 else output=lifetime.Add(ProductOutputCapability.Bind(launch.Output,ordinaryRun,launch.SnapshotWriteBudgetBytes,launch.VolumeFreeReserveBytes,launch.AuthorizedSource.SourceId));
 // Fail before opening/scanning the volume; never lower the authorized free-space reserve.
 if(launch.ExplicitRebuild){cancel.ThrowIfCancellationRequested();output.PreflightBuild();}
 string path=r.SnapshotPath;FileRecordStore store;var expectedCommit=committedReader!=null&&StringComparer.OrdinalIgnoreCase.Equals(committedReader.OwnedOutputRoot,launch.Output.Path)?committedReader.AuthoritySha256:null;var publisher=new ProductSourcePublisher(r,launch.RecordPath,launch.Output.Path,expectedCommit);
 // Cold input is always read-only; an explicit rebuild is never an error fallback.
 if(!launch.ExplicitRebuild&&committedReader==null&&!launch.CompoundCheckpointV2){ordinaryRun(()=>{lifetime.Add(new ProductNamespace.Pins(path,false));using var input=new FileStream(path,FileMode.Open,FileAccess.Read,FileShare.Read);cancel.ThrowIfCancellationRequested();var sha=HashCancellable(input,cancel);if(!sha.Equals(r.Hash,StringComparison.OrdinalIgnoreCase))throw new InvalidDataException("snapshot_hash");using var h=Snapshot.Open(path);r.CheckSnapshot(h);if(!h.IsComplete)throw new InvalidDataException("snapshot_incomplete");});}
 cancel.ThrowIfCancellationRequested();
 volume=lifetime.Add(openVolume(r.Guid));volume.Verify(root,r.Serial);var journal=volume.Query();long catchupTarget=journal.NextUsn;string drive=r.Root[..1];
 if(launch.CompoundCheckpointV2){metrics.Stage="restoring";phase("restoring");ordinaryRun(()=>{compoundReader=lifetime.Add(ProductCommitResolver.OpenCompatible(launch.RecordPath!,launch.AuthorizedSource,journal.JournalId,journal.EarliestReadableUsn,journal.NextUsn,launch.AllowVerifiedPrevious,cancel,requireLegacy:!launch.OwnedCommit));});r=compoundReader!.Record.Baseline;path=r.SnapshotPath;string compoundAuthority=Path.Combine(launch.Output.Path,ProductCompoundCheckpointWriter.AuthorityName);var expected=StringComparer.OrdinalIgnoreCase.Equals(compoundReader.AuthorityPath,compoundAuthority)?compoundReader.AuthoritySha256:null;compoundWriter=lifetime.Add(new ProductCompoundCheckpointWriter(deltaOutput!,compoundReader.Record,expected));}
 if(launch.ExplicitRebuild){
 if(launch.MemoryBudgetBytes<=0)throw new InvalidDataException("memory_budget_required");metrics.StartScanBudget(launch.MemoryBudgetBytes);metrics.Stage="building";phase("building");var scan=Stopwatch.StartNew();
 var result=volume.Scan(drive,r.RootId,journal,(files,dirs)=>{metrics.ReportScan(files,dirs);cancel.ThrowIfCancellationRequested();metrics.CheckScanBudget(launch.MemoryBudgetBytes,GC.GetTotalMemory);},cancel);
 metrics.ScanMs=scan.ElapsedMilliseconds;store=result.Store;exclusion?.FilterInitial(store);if(!store.IsComplete)throw new InvalidDataException("scanner_incomplete");var after=volume.Query();if(after.JournalId!=journal.JournalId||!after.Contains(journal.NextUsn))throw new InvalidDataException("journal_gap");catchupTarget=after.NextUsn;
 volume.Verify(root,r.Serial);cancel.ThrowIfCancellationRequested();phase("persisting");metrics.Stage="persisting";var write=Stopwatch.StartNew();path=output.Allocate();output.Run(()=>{cancel.ThrowIfCancellationRequested();SnapshotWriter.WriteProductBuild(store,path);using var saved=Snapshot.Open(path);if(saved.RootId!=r.RootId||saved.VolumeSerialNumber!=r.Serial||saved.JournalId!=store.JournalId||saved.NextUsn!=store.NextUsn)throw new InvalidDataException("snapshot_header_mismatch");using var input=File.OpenRead(path);publisher.Publish(path,saved.JournalId,saved.NextUsn,HashCancellable(input,cancel));store=ReleaseScanRowsAfterPublication(store,saved);});metrics.WriteMs=write.ElapsedMilliseconds;ReleaseBulkHeap();
 }else{
 if(!launch.CompoundCheckpointV2){metrics.Stage="restoring";phase("restoring");}
 if(journal.ResumeFailure(r.Journal,compoundReader?.Record.AppliedCursor??r.Cursor) is {} restoreFailure)
     throw new ProductSourceStartException("restoring",restoreFailure,null);
 using var h=Snapshot.Open(path);store=Metadata(h);if(compoundReader!=null)store.NextUsn=compoundReader.Record.AppliedCursor;
 }
 cancel.ThrowIfCancellationRequested();var open=Stopwatch.StartNew();indexer=new UsnIndexer();indexer._recordIndexes.Add(drive,compoundReader?.TakeLive()??committedReader?.TakeLive()??new LiveIndex(Snapshot.Open(path)));indexer._driveMetadata.Add(drive,UsnIndexer.CreateMetadata(store));exclusion?.ScrubCold(indexer._recordIndexes[drive]);metrics.ColdOpenMs=open.ElapsedMilliseconds;metrics.IndexBytes=new FileInfo(path).Length+(compoundReader?.Record.DeltaPath is {} deltaPath?new FileInfo(deltaPath).Length:0);
 var identity=new ReadOnlySourceIdentity(r.Guid,r.Serial,r.RootId.ToString(System.Globalization.CultureInfo.InvariantCulture),launch.AuthorizedSource.UserHash);
 bool VerifyRoot(){if(parentEnded.IsCompleted)return false;var current=ProductNamespace.Identity(rootPins!.Leaf,true);return current==root&&StringComparer.OrdinalIgnoreCase.Equals(ProductNamespace.VolumeGuid(r.Root),r.Guid);}
 monitor=new UsnMonitor(drive,store.JournalId,store.NextUsn,indexer,CancellationToken.None);if(exclusion!=null)monitor.BindProductOutput(exclusion);volume.Bind(monitor,root,r.Serial,VerifyRoot);
 var verifiedReplacement=compoundReader is {FellBack:false}?compoundReader.Record:null;
 var history=new ProductIndexHistory(launch.Output.Path,launch.SelectedOutput,launch.AuthorizedSource,verifiedReplacement);
 ProductRetirementScheduler.Report Maintain(CancellationToken token)
 {
  var result=compoundWriter==null?output.Maintain(token):compoundWriter.Maintain(token);
  int reclaimed=0;
  ordinaryRun(()=>reclaimed=history.Reclaim(token));
  return reclaimed>0?new("reclaimed",result.Generation):result;
 }
 owner=new ReadOnlySingleSourceOwner(indexer,monitor,drive,path,()=>!parentEnded.IsCompleted&&ProductNamespace.Identity(rootPins!.Leaf,true)==root,identity,output.Allocate,output.Run,publisher.CurrentRecordPath,publisher.PublishForOwner,publisher.CurrentGeneration,maintain:Maintain,compoundWriter:compoundWriter,initialPublished:compoundReader==null?null:new ReadOnlySingleSourceOwner.PublishedGeneration(path,compoundReader.Record.DeltaPath,r.Journal,compoundReader.Record.AppliedCursor,compoundReader.AuthorityPath,compoundReader.Record.Generation,metrics.IndexBytes),deferCheckpoints:true);indexer=null;
 phase("catching_up");metrics.Stage="catching_up";
 await ProductCatchUp.WaitAsync(monitor,owner,store.NextUsn,catchupTarget,metrics,parentEnded,cancel,stallLimit??ProductCatchUp.StallLimit);
 monitor=null;
 cancel.ThrowIfCancellationRequested();if(parentEnded.IsCompleted)throw new InvalidDataException("parent_retired");
 var session=new ReadOnlyApplicationSession(owner,parentEnded,lifetime,compoundReader?.FellBack??committedReader?.FellBack??false,launch.ExplicitRebuild?null:compoundReader?.Record.Generation??r.Generation,launch.ExplicitRebuild?null:compoundReader?.Record.AppliedCursor??r.Cursor,compoundReader?.Record);owner.EnableCheckpoints();owner=null;transferred=true;metrics.Stage="observing";phase("observing");return session;
 }catch(Exception failure){
 if(metrics.Stage=="catching_up"&&owner is {CheckpointsEnabled:false})
     stalledExit=failure is OperationCanceledException?2:ProductCatchUp.UnresponsiveExitCode;
 throw ProductSourceStartException.Classify(metrics.Stage,failure);}
 finally{
 if(!transferred){Exception? closingFailure=null;try{if(owner!=null){
     var close=owner.DisposeAsync().AsTask();
     // The dedicated per-drive process may exit if native I/O will not release.
     // During catch-up no checkpoint writer is admitted, so its on-disk authority is safe.
     if(stalledExit is int code&&exitBeforeReady!=null&&await Task.WhenAny(close,Task.Delay(closeLimit??ProductCatchUp.CloseLimit))!=close)
         exitBeforeReady(code);
     await close;
 }}catch(Exception e){closingFailure=e;}
 try{if(monitor!=null){monitor.Dispose();try{await monitor.ReadOnlyCompletion;}catch(OperationCanceledException){}}}catch(Exception e){closingFailure??=e;}
 try{indexer?.Dispose();}catch(Exception e){closingFailure??=e;}
 finally{if(closingFailure!=null)lifetime.RetainUnknown();else{lifetime.ConfirmOwnerClosed();lifetime.Dispose();}}
 if(closingFailure!=null)throw new ProductSourceStartException("closing","resource_close_failure",closingFailure is Win32Exception w?w.NativeErrorCode:null);
 }
 process.Refresh();metrics.CpuMs=(long)(process.TotalProcessorTime-cpu).TotalMilliseconds;metrics.PeakWorkingSetBytes=process.PeakWorkingSet64;process.Dispose();
 }
 }
 // The per-volume owner has finished its bulk write and no longer needs the scanner
 // heap. Return its large idle segments before beginning to serve live searches.
 internal static void ReleaseBulkHeap()
 {
     const long Threshold = 128L * 1024 * 1024;
     if (Math.Max(GC.GetTotalMemory(false), GC.GetGCMemoryInfo().TotalCommittedBytes) < Threshold) return;
     GC.Collect(GC.MaxGeneration, GCCollectionMode.Aggressive, blocking: true, compacting: true);
 }

 // Only called after immutable snapshot verification AND durable source publication.
 // Runtime metadata needs no scanner rows; clear shared result references too.
 internal static FileRecordStore ReleaseScanRowsAfterPublication(FileRecordStore scanned,Snapshot saved){var metadata=Metadata(saved);scanned.ReleaseScanRows();return metadata;}
 internal static void VerifyAuthorization(ProductSourceRecord record,ProductAuthorizedSource expected){if(expected.SourceId.Length!=32||!expected.SourceId.All(Uri.IsHexDigit)||expected.RootId==0||!expected.VolumeGuid.StartsWith(@"\\?\Volume{")||!expected.VolumeGuid.EndsWith(@"}\")||!Guid.TryParseExact(expected.VolumeGuid[11..^2],"D",out _)||record.SourceId!=expected.SourceId||!StringComparer.OrdinalIgnoreCase.Equals(record.Root,expected.Root)||!StringComparer.OrdinalIgnoreCase.Equals(record.Guid,expected.VolumeGuid)||record.Serial!=expected.Serial32||record.RootId!=expected.RootId||expected.UserHash.Length!=64||!expected.UserHash.All(Uri.IsHexDigit))throw new InvalidDataException("source_authorization_mismatch");}
 internal static string HashCancellable(Stream input,CancellationToken cancel){using var hash=IncrementalHash.CreateHash(HashAlgorithmName.SHA256);var buffer=new byte[1024*1024];int n;while((n=input.Read(buffer))!=0){cancel.ThrowIfCancellationRequested();hash.AppendData(buffer,0,n);}cancel.ThrowIfCancellationRequested();return Convert.ToHexString(hash.GetHashAndReset());}
 internal static UsnJournalInfo QueryStrict(SafeFileHandle h){var bytes=new byte[56];if(!Win32Api.DeviceIoControl(h,Win32Api.FSCTL_QUERY_USN_JOURNAL,IntPtr.Zero,0,bytes,56,out var returned,IntPtr.Zero))throw new Win32Exception(System.Runtime.InteropServices.Marshal.GetLastWin32Error());if(returned<56)throw new InvalidDataException("journal_response_size");return UsnJournalInfo.FromBuffer(bytes);}
 static FileRecordStore Metadata(Snapshot h)=>new(){SourceKey=h.SourceKey,SourceKind=h.SourceKind,IdKind=h.IdKind,FileSystemType=h.FileSystemType,VolumeSerialNumber=h.VolumeSerialNumber,RootId=h.RootId,JournalId=h.JournalId,NextUsn=h.NextUsn,IsComplete=h.IsComplete};
}
