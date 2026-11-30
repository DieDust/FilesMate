using System.Diagnostics;
using System.Security.Cryptography;
using System.Security.Principal;
using System.Text;
using System.Text.Json;
using FilesMate.Lertaro.ProductContract;
using Lertaro.Core.DriveMonitoring;
namespace Lertaro.Core;
public static class ReadOnlyProductBootstrap {
 internal delegate Task<ReadOnlyApplicationSession> SourceFactory(ProductSourceLaunch launch,OrdinaryPipeVisibility.OrdinaryWriter writer,Task parentEnded,CancellationToken cancel,Action<string> phase);
 public static Task<int> RunAsync(string[] args) => RunNativeAsync(args, false);
 public static Task<int> RunAuthorizedResumeAsync(string[] args) => RunNativeAsync(args, true);
 static Task<int> RunNativeAsync(string[] args, bool restoreOnly){var metrics=new ProductFactoryMetrics();return RunCoreAsync(args,(launch,writer,parent,cancel,phase)=>NativeFactory(launch,writer,parent,cancel,phase,metrics),metrics,restoreOnly);}
 // Assembly-internal test seam; not selectable by CLI, plan, endpoint, or production host.
 internal static Task<int> RunInjectedAsync(string[] args,SourceFactory factory)=>RunCoreAsync(args,factory);
 static Task<ReadOnlyApplicationSession> NativeFactory(ProductSourceLaunch launch,OrdinaryPipeVisibility.OrdinaryWriter writer,Task parentEnded,CancellationToken cancel,Action<string> phase,ProductFactoryMetrics metrics){
 void Ordinary(Action action)=>writer.Run(()=>{using var selectedScope=launch.SelectedOutput?.Enter();using var pins=new ProductNamespace.Pins(launch.Output.Path,true);ProductOutputPrivacy.Require(launch.Output.Path);action();});
 return ProductLiveSourceFactory.OpenAsync(launch,Ordinary,parentEnded,cancel,phase,metrics,Environment.Exit);
 }
 static async Task<int> RunCoreAsync(string[] args,SourceFactory sourceFactory,ProductFactoryMetrics? metrics=null,bool restoreOnly=false){
 // This entry is not ServiceProgram and never installs services or initializes default logging.
 Logger.MinimumLevel=(LogLevel)(-1);
 try{
 if(args.Length!=7||args[0]!="--live-bootstrap"||!uint.TryParse(args[1],out var pid)||pid==0||!ulong.TryParse(args[6],out var incarnation)||incarnation==0)throw new InvalidDataException("bootstrap_arguments");
 var ids=new Guid[4];for(int i=0;i<4;i++)if(!Guid.TryParseExact(args[i+2],"N",out ids[i])||ids[i]==Guid.Empty)throw new InvalidDataException("bootstrap_arguments");if(ids.Distinct().Count()!=4)throw new InvalidDataException("bootstrap_arguments");
 using var identity=WindowsIdentity.GetCurrent();string sid=identity.User?.Value??throw new InvalidDataException("bootstrap_identity");
 using var caller=new OrdinaryPipeVisibility(pid,sid);using var lifetimeStop=new CancellationTokenSource();var parentEnded=caller.WaitForParentExitAsync(lifetimeStop.Token);
 using var deadline=new CancellationTokenSource(TimeSpan.FromSeconds(30));var parentCancel=CancelWhenParentEnds(parentEnded,deadline,lifetimeStop.Token);
 try{
 string prefix="FilesMate-Lertaro-";using var bootstrap=SameUserPipeEndpoint.Create(prefix+ids[0].ToString("N"),sid);
 await bootstrap.WaitForConnectionAsync(deadline.Token);var body=await ProductBootstrapPlan.ReadFrame(bootstrap,deadline.Token,()=>caller.AuthenticateRequest(bootstrap));caller.AuthenticateRequest(bootstrap);deadline.Token.ThrowIfCancellationRequested();
 var plan=ProductBootstrapPlan.Parse(body);string userHash=Convert.ToHexString(SHA256.HashData(Encoding.UTF8.GetBytes(sid)));var launch=plan.Launch(userHash);
 if (restoreOnly && (launch.ExplicitRebuild || launch.RecordPath == null || plan.Visibility != "ordinary_visible"))
     throw new InvalidDataException("scheduled_restore_requires_existing_ordinary_source");
 var mode=plan.Visibility=="ordinary_visible"?MetadataVisibilityMode.OrdinaryVisible:MetadataVisibilityMode.ExplicitOwnerAuthorizedMetadata;
 using var visible=mode==MetadataVisibilityMode.OrdinaryVisible?new OrdinaryPipeVisibility(pid,sid,plan.Root,plan.Serial64,launch.AuthorizedSource.RootId,mode):null;
 await using var endpoint=new ReadOnlyProductLiveEndpoint(prefix+ids[1].ToString("N"),prefix+ids[2].ToString("N"),sid,plan.SourceId,plan.Root,ids[3],incarnation,mode,caller,visible,parentEnded,(writer,cancel,phase)=>sourceFactory(launch,writer,parentEnded,cancel,phase),launch.CompoundCheckpointV2,metrics,launch.AllowAggregateTelemetry);
 endpoint.RequireConnectedTransport();
 var ready=JsonSerializer.SerializeToUtf8Bytes(new{phase="connected",compound_checkpoint_v2=true,checkpoint_mode=launch.CompoundCheckpointV2?"base_delta_v2":"snapshot_v1",pid=Environment.ProcessId,source_id=plan.SourceId,incarnation,plan_sha256=Convert.ToHexString(SHA256.HashData(body)),query_endpoint=prefix+ids[1].ToString("N"),control_endpoint=prefix+ids[2].ToString("N")});
 if(ready.Length>4096)throw new InvalidDataException("bootstrap_ready_size");var readyHeader=new byte[4];System.Buffers.Binary.BinaryPrimitives.WriteInt32LittleEndian(readyHeader,ready.Length);await bootstrap.WriteAsync(readyHeader,deadline.Token);await bootstrap.WriteAsync(ready,deadline.Token);await bootstrap.FlushAsync(deadline.Token);var ack=new byte[1];await bootstrap.ReadExactlyAsync(ack,deadline.Token);caller.AuthenticateRequest(bootstrap);if(ack[0]!=0xAC)throw new InvalidDataException("bootstrap_ack");bootstrap.Disconnect();deadline.CancelAfter(Timeout.InfiniteTimeSpan);
 await endpoint.Completion;await endpoint.DisposeAsync();var failure=endpoint.FailureCode;if(failure!=null){Console.WriteLine(JsonSerializer.Serialize(new{phase="failed",code=failure,os_code=endpoint.FailureOsCode,actual_closed=true}));return 3;}Console.WriteLine(JsonSerializer.Serialize(new{phase="closed",actual_closed=true}));return 0;
 }finally{lifetimeStop.Cancel();try{await parentCancel;}catch(OperationCanceledException){}}
 }catch(OperationCanceledException){Console.WriteLine("{\"phase\":\"failed\",\"code\":\"bootstrap_cancelled\"}");return 2;}
 catch{Console.WriteLine("{\"phase\":\"failed\",\"code\":\"bootstrap_rejected\"}");return 3;}
 }
 static async Task CancelWhenParentEnds(Task parent,CancellationTokenSource deadline,CancellationToken stop){if(await Task.WhenAny(parent,Task.Delay(Timeout.Infinite,stop))==parent)deadline.Cancel();}
}
