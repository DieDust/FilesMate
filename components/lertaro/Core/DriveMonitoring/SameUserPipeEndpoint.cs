using System.IO.Pipes;
using System.Security.Principal;
using Lertaro.Core.Services.Pipe;
namespace FilesMate.Lertaro.ProductContract;
public static class SameUserPipeEndpoint
{
    // Reuses the pinned upstream SID-based elevation-crossing factory, never
    // machine-wide Create() or PipeOptions.CurrentUserOnly's token-owner check.
    public static NamedPipeServerStream Create(string endpoint,string authorizedOwnerSid)
    {
        string prefix=endpoint.StartsWith("FilesMate-Lertaro-QA-",StringComparison.Ordinal)?"FilesMate-Lertaro-QA-":"FilesMate-Lertaro-";
        if(!endpoint.StartsWith(prefix,StringComparison.Ordinal)||
           !Guid.TryParseExact(endpoint[prefix.Length..],"N",out _))throw new UnauthorizedAccessException("endpoint_invalid");
        using var user=WindowsIdentity.GetCurrent();
        if(user.User?.Value!=authorizedOwnerSid)throw new UnauthorizedAccessException("owner_identity_mismatch");
        var acl=PipeSecurityFactory.CreateCurrentUserOnly()??throw new UnauthorizedAccessException("pipe_acl_unavailable");
        return NamedPipeServerStreamAcl.Create(endpoint,PipeDirection.InOut,1,PipeTransmissionMode.Byte,
            PipeOptions.Asynchronous|(PipeOptions)0x00080000,4096,4096,acl);
    }
}
