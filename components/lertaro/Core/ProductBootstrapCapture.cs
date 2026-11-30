using System.Globalization;
using System.Security.Principal;
using System.Text.Json;
using System.Text.Json.Serialization;
using Lertaro.Core.DriveMonitoring;
namespace Lertaro.Core;
[JsonUnmappedMemberHandling(JsonUnmappedMemberHandling.Disallow)]
public sealed record ProductSourceCaptureRequest(string SourceId,string Root,string OutputPath,string OutputNonce,string? RecordPath,string Intent,string Visibility,long MemoryBudgetBytes,bool OwnedCommit=false,bool AllowVerifiedPrevious=false,[property:JsonIgnore(Condition=JsonIgnoreCondition.WhenWritingNull)]long? SnapshotWriteBudgetBytes=null,[property:JsonIgnore(Condition=JsonIgnoreCondition.WhenWritingNull)]long? VolumeFreeReserveBytes=null,bool CreatePrivateOutput=false,[property:JsonIgnore(Condition=JsonIgnoreCondition.WhenWritingDefault)]bool CompoundCheckpointV2=false,[property:JsonIgnore(Condition=JsonIgnoreCondition.WhenWritingNull)]string? SelectedOutputParent=null,[property:JsonIgnore(Condition=JsonIgnoreCondition.WhenWritingNull)]ulong? SelectedOutputParentSerial64=null,[property:JsonIgnore(Condition=JsonIgnoreCondition.WhenWritingNull)]string? SelectedOutputParentId=null,[property:JsonIgnore(Condition=JsonIgnoreCondition.WhenWritingDefault)]bool OutputParentIsIndexContainer=false,[property:JsonIgnore(Condition=JsonIgnoreCondition.WhenWritingNull)]string? OutputParentNonce=null,[property:JsonIgnore(Condition=JsonIgnoreCondition.WhenWritingNull)]uint? OutputLeaseOwnerPid=null,[property:JsonIgnore(Condition=JsonIgnoreCondition.WhenWritingNull)]ulong? OutputLeaseOwnerCreationTime=null,[property:JsonIgnore(Condition=JsonIgnoreCondition.WhenWritingDefault)]bool AllowAggregateTelemetry=false);
public static class ProductBootstrapCapture {
 // Ordinary, explicit user-selected source metadata only. No native volume handle, journal, or scan.
 public static byte[] Capture(ProductSourceCaptureRequest request){
 using var identity=WindowsIdentity.GetCurrent();if(new WindowsPrincipal(identity).IsInRole(WindowsBuiltInRole.Administrator))throw new InvalidDataException("ordinary_capture_required");
 var selected=ProductSelectedOutput.Parse(request.SelectedOutputParent,request.SelectedOutputParentSerial64,request.SelectedOutputParentId,request.OutputPath,request.RecordPath,request.OutputParentIsIndexContainer,request.OutputParentNonce);
 if(selected!=null&&!request.OutputParentIsIndexContainer)throw new InvalidDataException("selected_output_container_required");
 if(selected!=null&&!request.CreatePrivateOutput&&
    (!request.CompoundCheckpointV2||!request.OwnedCommit||request.Intent!="restore"||
     !StringComparer.OrdinalIgnoreCase.Equals(request.RecordPath,Path.Combine(request.OutputPath,ProductCompoundCheckpointWriter.AuthorityName))))
     throw new InvalidDataException("private_output_exists");
 using var selectedScope=selected?.Enter();
 if(request.Root.Length!=3||ProductNamespace.LocalPath(request.Root)!=request.Root)throw new InvalidDataException("whole_volume_source_required");
 using var rootPins=new ProductNamespace.Pins(request.Root,true);var root=ProductNamespace.Identity(rootPins.Leaf,true);var guid=ProductNamespace.VolumeGuid(request.Root);
 // Validate the request before any optional creation; placeholder output identity is syntax-only.
 _=new ProductBootstrapPlan(request.CompoundCheckpointV2?3:request.OwnedCommit?2:1,request.Intent,request.Visibility,request.SourceId,request.Root,guid,root.Serial32,root.Serial64,root.Id.ToString(CultureInfo.InvariantCulture),request.RecordPath,request.OutputPath,root.Serial64,"1",request.OutputNonce,request.MemoryBudgetBytes,request.OwnedCommit,request.AllowVerifiedPrevious,request.SnapshotWriteBudgetBytes,request.VolumeFreeReserveBytes,request.CompoundCheckpointV2,request.SelectedOutputParent,request.SelectedOutputParentSerial64,request.SelectedOutputParentId,request.OutputParentIsIndexContainer,request.OutputParentNonce,request.AllowAggregateTelemetry).Launch(new string('0',64));
 using var created=request.CreatePrivateOutput?ProductPrivateOutput.Create(request.OutputPath,request.OutputNonce):null;
 using var outputPins=new ProductNamespace.Pins(request.OutputPath,true);ProductOutputPrivacy.Require(request.OutputPath);var output=ProductOutputCapability.CaptureOrdinary(request.OutputPath,request.OutputNonce);
 var plan=new ProductBootstrapPlan(request.CompoundCheckpointV2?3:request.OwnedCommit?2:1,request.Intent,request.Visibility,request.SourceId,request.Root,guid,root.Serial32,root.Serial64,root.Id.ToString(CultureInfo.InvariantCulture),request.RecordPath,output.Path,output.Serial64,output.FileId.ToString(CultureInfo.InvariantCulture),output.Nonce,request.MemoryBudgetBytes,request.OwnedCommit,request.AllowVerifiedPrevious,request.SnapshotWriteBudgetBytes,request.VolumeFreeReserveBytes,request.CompoundCheckpointV2,request.SelectedOutputParent,request.SelectedOutputParentSerial64,request.SelectedOutputParentId,request.OutputParentIsIndexContainer,request.OutputParentNonce,request.AllowAggregateTelemetry);
 var launch=plan.Launch(new string('0',64)); // Syntax only. Helper derives actual user hash from authenticated token.
 if(request.RecordPath!=null){
 if(request.OwnedCommit){string parent=Path.GetDirectoryName(request.RecordPath)!;using var pins=new ProductCommitNamespace.Parents(parent);using var gate=ProductCommitNamespace.Gate(parent,false,CancellationToken.None);using var input=ProductCommitNamespace.PinFile(request.RecordPath);if(request.CompoundCheckpointV2&&StringComparer.OrdinalIgnoreCase.Equals(Path.GetFileName(request.RecordPath),"current.compound.source.json")){var compound=ProductSourceRecord.LoadCompatible(input);ProductLiveSourceFactory.VerifyAuthorization(compound.Baseline,launch.AuthorizedSource);}else{var pair=ProductSourceRecord.LoadCommit(input);ProductLiveSourceFactory.VerifyAuthorization(pair.Current,launch.AuthorizedSource);}}
 else{using var recordPins=new ProductNamespace.Pins(request.RecordPath,false);var record=ProductSourceRecord.Load(request.RecordPath);ProductLiveSourceFactory.VerifyAuthorization(record,launch.AuthorizedSource);}
 }
 if(ProductNamespace.Identity(rootPins.Leaf,true)!=root||!StringComparer.OrdinalIgnoreCase.Equals(ProductNamespace.VolumeGuid(request.Root),guid))throw new InvalidDataException("source_identity_changed");
 return JsonSerializer.SerializeToUtf8Bytes(plan);
 }
 public static async Task<int> RunAsync(string[] args){
 if(args.Length==1&&args[0]=="--create-output-container")return await ProductOutputContainer.RunAsync();
 if(args.Length==1&&args[0]=="--preview-retired-generations")return await ProductRetirementPreview.RunAsync();
 if(args.Length!=1||args[0]!="--capture-source-plan")return 2;
 try{using var deadline=new CancellationTokenSource(TimeSpan.FromSeconds(10));using var input=Console.OpenStandardInput();using var buffer=new MemoryStream();var block=new byte[4096];int n;while((n=await input.ReadAsync(block,deadline.Token))>0){if(buffer.Length+n>65536)throw new InvalidDataException("capture_request_large");buffer.Write(block,0,n);}var bytes=buffer.ToArray();using var document=JsonDocument.Parse(bytes);var keys=new HashSet<string>(StringComparer.Ordinal);foreach(var field in document.RootElement.EnumerateObject())if(!keys.Add(field.Name))throw new InvalidDataException("capture_duplicate");var request=JsonSerializer.Deserialize<ProductSourceCaptureRequest>(bytes)??throw new InvalidDataException("capture_request");using var outputLease=request.SelectedOutputParent!=null?ProductOutputVolumeLease.OpenForCapture(request.SelectedOutputParentSerial64??throw new InvalidDataException("selected_output_parent_invalid"),request.OutputLeaseOwnerPid,request.OutputLeaseOwnerCreationTime):null;var plan=Capture(request);using var output=Console.OpenStandardOutput();await output.WriteAsync(plan,deadline.Token);await output.FlushAsync(deadline.Token);return 0;}
 catch(Exception e){var safe=ProductSourceStartException.Classify("capture",e);var code=safe is ProductSourceStartException p?p.Code:"capture_cancelled";Console.Error.WriteLine(JsonSerializer.Serialize(new{stage="capture",code}));return 3;}
 }
}
