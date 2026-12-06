using System.ComponentModel;
using System.Diagnostics;
using System.Reflection;
using System.Security.Principal;
using System.Text.Json;
using Pane.Services.Traffic;

internal static class TrafficSetupEntry
{
    static int Main(string[] args)
    {
        var check = args is ["--check-first-install"];
        var interactive = args is ["--install-interactive"];
        var install = args is ["--install-release"] or ["--install-release", _];
        var stage = install || args is ["--stage-release"];
        var release = check || stage || interactive || args is ["--verify-release"];
        if (!release && args is not ["--verify-payload"])
        {
            Console.Error.WriteLine("Usage: Pane.TrafficSetup.exe --verify-payload | --verify-release | --check-first-install | --stage-release | --install-release | --install-interactive");
            return 2;
        }

        var phase = release ? "signature verification" : "payload verification";
        try
        {
            var assembly = Assembly.GetExecutingAssembly();
            var executable = Environment.ProcessPath;
            using var locked = interactive && executable != null ? File.Open(executable, FileMode.Open, FileAccess.Read, FileShare.Read) : null;
            var trusted = false;
            if (release)
            {
                var signer = assembly.GetCustomAttributes<AssemblyMetadataAttribute>()
                    .SingleOrDefault(attribute => attribute.Key == "TrafficReleaseSignerSha256")?.Value;
                trusted = executable != null && TrafficReleaseTrust.Verify(executable, signer);
                if (!trusted && !check)
                {
                    Console.Error.WriteLine("Traffic setup refused: a trusted signature from the pinned release signer is required.");
                    return 3;
                }
            }
            if (interactive)
            {
                phase = "elevation";
                return Elevate(executable!);
            }
            SecurityIdentifier? user = null;
            if (stage || check)
            {
                phase = "administrator check";
                using var identity = WindowsIdentity.GetCurrent();
                var userSid = identity.User;
                var elevated = userSid != null && new WindowsPrincipal(identity).IsInRole(WindowsBuiltInRole.Administrator);
                if (check)
                {
                    Console.WriteLine($"trustedReleaseSignature={trusted}; elevatedAdministrator={elevated}; account={identity.Name}");
                    user = elevated ? userSid : null;
                }
                else if (!elevated)
                {
                    Console.Error.WriteLine("Traffic setup refused: run the signed helper from an elevated Administrator terminal.");
                    return 4;
                }
                else if (install && args.Length == 2 && userSid!.Value != args[1])
                {
                    Console.Error.WriteLine("Traffic setup requires elevation using the same Windows account.");
                    return 6;
                }
                else user = userSid;
            }
            var installed = false;
            if (install || check)
            {
                phase = "existing service check";
                installed = TrafficServiceIdentity.IsInstalled();
                if (check) Console.WriteLine($"paneTrafficInstalled={installed}");
                else if (installed)
                {
                    Console.Error.WriteLine("Traffic setup refused: PaneTraffic is already installed; no changes were made.");
                    return 5;
                }
            }
            phase = "payload verification";
            var name = TrafficPreviewPayload.ArchiveName;
            using var archive = assembly.GetManifestResourceStream(name) ?? throw new InvalidDataException("Missing embedded traffic archive.");
            using var manifest = assembly.GetManifestResourceStream(name + ".manifest.json") ?? throw new InvalidDataException("Missing embedded traffic manifest.");
            using var verified = TrafficPreviewPayload.OpenVerified(archive, archive.Length, manifest, manifest.Length, out var digest);
            if (check)
            {
                var code = !trusted ? 3 : user == null ? 4 : installed ? 5 : 0;
                Console.WriteLine($"payloadSha256={digest}; firstInstallPrerequisitesMet={code == 0}");
                return code;
            }
            if (stage)
            {
                phase = "protected staging";
                var version = TrafficServiceStaging.Stage(verified, digest);
                if (install)
                {
                    phase = "service installation";
                    TrafficServiceInstall.Install(version, user!);
                }
            }
            else
            {
                Console.WriteLine($"payloadSha256={digest}");
            }
            return 0;
        }
        catch (Exception error) when (error is IOException or InvalidDataException or JsonException or InvalidOperationException or KeyNotFoundException or ArgumentException or FormatException or UnauthorizedAccessException or System.Security.SecurityException or Win32Exception)
        {
            Console.Error.WriteLine($"Traffic setup failed during {phase}: {error.Message}");
            return 1;
        }
    }

    static int Elevate(string executable)
    {
        using var identity = WindowsIdentity.GetCurrent();
        var user = identity.User ?? throw new InvalidOperationException("Could not identify the requesting account.");
        var start = new ProcessStartInfo(executable)
        {
            UseShellExecute = true,
            Verb = "runas",
            WorkingDirectory = Environment.SystemDirectory,
        };
        start.ArgumentList.Add("--install-release");
        start.ArgumentList.Add(user.Value);
        try
        {
            using var process = Process.Start(start) ?? throw new InvalidOperationException("Could not start elevated traffic setup.");
            process.WaitForExit();
            return process.ExitCode;
        }
        catch (Win32Exception error) when (error.NativeErrorCode == 1223)
        {
            return 1223;
        }
    }
}
