using System.Diagnostics;
using System.IO.Compression;
using System.Reflection;
using System.Runtime.InteropServices;
using Microsoft.Win32;
using Pane.Services.Setup;

internal static partial class Spark233Setup
{
    [STAThread]
    static int Main(string[] args)
    {
        try
        {
            string launchDirectory = Environment.CurrentDirectory;
            Environment.CurrentDirectory = Path.GetTempPath();
            using var installDir = Registry.CurrentUser.OpenSubKey(@"Software\Microsoft\Windows\CurrentVersion\Uninstall\spark233");
            string? registered = installDir?.GetValue("InstallLocation") as string;
            string root = registered ?? Path.Combine(
                Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "Programs", "spark233");
            bool autostart = false;
            string? portable = null;
            switch (args)
            {
                case ["--update", var parent, var executable] when int.TryParse(parent, out int pid) && pid > 0:
                    executable = Path.GetFullPath(executable, launchDirectory);
                    if (!string.Equals(Path.GetFileName(executable), "spark233.exe", StringComparison.OrdinalIgnoreCase)
                        || !File.Exists(executable))
                        throw new IOException("The application to update is missing.");
                    if (registered == null || !string.Equals(executable, Path.Combine(registered, "app", "spark233.exe"),
                        StringComparison.OrdinalIgnoreCase))
                        portable = Path.GetDirectoryName(executable);
                    Process? owner;
                    try { owner = Process.GetProcessById(pid); }
                    catch (ArgumentException) { owner = null; }
                    using (owner) owner?.WaitForExit();
                    break;
                case ["-InstallDir", var directory, .. var options] when options is [] or ["-Autostart"]:
                    root = Path.GetFullPath(directory, launchDirectory);
                    autostart = options.Length != 0;
                    break;
                case ["-Autostart"]:
                    autostart = true;
                    break;
                case []:
                    break;
                default:
                    throw new ArgumentException("Use -InstallDir <path> and optionally -Autostart.");
            }
            Install(root, autostart, portable);
            return 0;
        }
        catch (Exception error)
        {
            MessageBox(0, error.Message, "spark233 Setup", 0x10);
            return 1;
        }
    }

    static void Install(string root, bool autostart, string? portable)
    {
        string temporary = Directory.CreateTempSubdirectory("spark233-setup-").FullName;
        try
        {
            var assembly = Assembly.GetExecutingAssembly();
            using var payload = assembly.GetManifestResourceStream("payload.zip")
                ?? throw new InvalidDataException("The installer is missing its application files.");
            using var archive = new ZipArchive(payload);
            archive.ExtractToDirectory(temporary);

            if (portable != null)
            {
                UpdatePortable(Path.Combine(temporary, "payload"), portable);
                return;
            }

            var start = new ProcessStartInfo(
                Path.Combine(Environment.SystemDirectory, @"WindowsPowerShell\v1.0\powershell.exe"))
            {
                UseShellExecute = false,
                CreateNoWindow = true,
                WorkingDirectory = temporary,
            };
            foreach (string arg in new[]
            {
                "-NoProfile", "-ExecutionPolicy", "Bypass", "-File",
                Path.Combine(temporary, "install-spark233.ps1"), "-InstallDir", root,
                "-DisplayVersion", assembly.GetName().Version is { Revision: > 0 } version
                    ? version.ToString(4) : assembly.GetName().Version!.ToString(3),
            })
                start.ArgumentList.Add(arg);
            if (autostart) start.ArgumentList.Add("-Autostart");
            start.RedirectStandardError = true;
            using var installer = Process.Start(start)!;
            string errors = installer.StandardError.ReadToEnd();
            installer.WaitForExit();
            if (installer.ExitCode != 0)
                throw new IOException($"Installation failed (exit {installer.ExitCode}).\n{errors}");

            string app = Path.Combine(Path.GetFullPath(root), "app");
            Process.Start(new ProcessStartInfo(Path.Combine(app, "spark233.exe")) { WorkingDirectory = app })?.Dispose();
        }
        finally
        {
            SetupFiles.Delete(temporary);
        }
    }

    static void UpdatePortable(string payload, string directory)
    {
        SetupFiles.Check(directory);
        string work = Path.Combine(directory, ".spark233-update-" + Guid.NewGuid().ToString("N"));
        string incoming = Path.Combine(work, "incoming");
        string backup = Path.Combine(work, "backup");
        var moved = new Stack<(string From, string To)>();
        var createdDirectories = new List<string>();
        string? replacing = null;
        try
        {
            SetupFiles.Copy(payload, incoming);
            Directory.CreateDirectory(backup);
            foreach (string source in Directory.GetFiles(incoming, "*", SearchOption.AllDirectories))
            {
                string relative = Path.GetRelativePath(incoming, source);
                replacing = relative;
                string target = Path.Combine(directory, relative);
                for (string path = target; path != directory; path = Path.GetDirectoryName(path)!)
                {
                    SetupFiles.Check(path);
                    if (path != target && !Directory.Exists(path))
                        createdDirectories.Add(path);
                }
                Directory.CreateDirectory(Path.GetDirectoryName(target)!);
                if (File.Exists(target))
                {
                    string saved = Path.Combine(backup, relative);
                    Directory.CreateDirectory(Path.GetDirectoryName(saved)!);
                    File.Move(target, saved);
                    moved.Push((saved, target));
                }
                File.Move(source, target);
                moved.Push((target, source));
            }
            replacing = null;
            Process.Start(new ProcessStartInfo(Path.Combine(directory, "spark233.exe"))
                { WorkingDirectory = directory })?.Dispose();
        }
        catch (Exception error)
        {
            while (moved.TryPop(out var move))
                File.Move(move.From, move.To);
            foreach (string path in createdDirectories.OrderByDescending(path => path.Length))
                if (Directory.Exists(path) && !Directory.EnumerateFileSystemEntries(path).Any())
                    Directory.Delete(path);
            SetupFiles.Delete(work);
            if (replacing != null && error is IOException)
                throw new IOException($"Could not replace '{replacing}'. {error.Message}", error);
            throw;
        }
        SetupFiles.Delete(work);
    }

    [LibraryImport("user32.dll", EntryPoint = "MessageBoxW", StringMarshalling = StringMarshalling.Utf16)]
    private static partial int MessageBox(nint owner, string text, string caption, uint flags);
}
