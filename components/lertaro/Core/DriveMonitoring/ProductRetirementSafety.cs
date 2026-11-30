namespace Lertaro.Core.DriveMonitoring;
internal interface ICommittedOwnerLifetime {void ConfirmOwnerClosed();void RetainUnknown();}
// Strong process-lifetime roots: never weak/finalizer dependent, never cleared by retry.
// Other processes remain blocked by retained actual no-delete file handles.
internal static class ProductRetirementSafety {
 static readonly object gate=new();static readonly Dictionary<string,List<object>> retained=new(StringComparer.OrdinalIgnoreCase);static readonly HashSet<ProductFileIdentity> identities=new();
 static string Key(string path){var p=Path.GetFullPath(path);return p.Length>3?p.TrimEnd(Path.DirectorySeparatorChar,Path.AltDirectorySeparatorChar):p;}
 internal static void RetainUnknown(string output,object resources){lock(gate){var root=Key(output);if(!retained.TryGetValue(root,out var list))retained.Add(root,list=new());list.Add(resources);try{using var pin=new ProductNamespace.Pins(root,true);identities.Add(ProductNamespace.Identity(pin.Leaf,true));}catch{/* Already strongly retained/path-latched; actual retained leaf handles remain final cross-process gate. */}}}
 internal static void RequireKnown(string output){lock(gate){var root=Key(output);if(retained.ContainsKey(root))throw new InvalidOperationException("retirement_close_unknown");using var pin=new ProductNamespace.Pins(root,true);if(identities.Contains(ProductNamespace.Identity(pin.Leaf,true)))throw new InvalidOperationException("retirement_close_unknown");}}
}