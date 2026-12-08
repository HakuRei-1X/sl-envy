using System;
using System.IO;
using System.IO.Compression;
using System.Diagnostics;
using System.Collections.Generic;
using System.Reflection;
using System.Security.Cryptography;
using System.Windows.Forms;

class OfflineLauncher {
    const string ManifestHash = "MANIFEST_HASH";
    static string Digest(Stream data) {
        using (var hash = SHA256.Create()) return BitConverter.ToString(hash.ComputeHash(data)).Replace("-", "");
    }
    static bool Valid(string path, string digest) {
        if (!File.Exists(path)) return false;
        using (var stream = File.OpenRead(path)) return Digest(stream) == digest;
    }
    static void CheckDirectory(string root, string path) {
        for (var dir = new DirectoryInfo(path); dir != null; dir = dir.Parent) {
            if (dir.Exists && (dir.Attributes & FileAttributes.ReparsePoint) != 0)
                throw new IOException("Unexpected redirected package directory.");
            if (String.Equals(dir.FullName, root, StringComparison.OrdinalIgnoreCase)) break;
        }
    }
    [STAThread]
    static int Main() {
        try {
            string root = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "SL Envy", "Offline");
            string dest = Path.Combine(root, ManifestHash);
            CheckDirectory(root,dest);
            Directory.CreateDirectory(dest);
            using (var mutex = new System.Threading.Mutex(false,"Local\\SlEnvyOffline" + ManifestHash)) {
                try { mutex.WaitOne(); } catch (System.Threading.AbandonedMutexException) {}
                try {
                    using (var archive = ZipFile.OpenRead(Assembly.GetExecutingAssembly().Location)) {
                        var manifest = archive.GetEntry("package.sha256");
                        using (var data = manifest.Open()) if (Digest(data) != ManifestHash) throw new InvalidDataException("Package manifest failed verification.");
                        var allowed = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
                        var directories = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
                        using (var reader = new StreamReader(manifest.Open())) {
                            string line;
                            while ((line = reader.ReadLine()) != null) {
                                int split = line.IndexOf(' ',66);
                                string hash = line.Substring(0,64), name = line.Substring(split+1);
                                long size = long.Parse(line.Substring(66,split-66));
                                string path = Path.GetFullPath(Path.Combine(dest,name));
                                if (!path.StartsWith(dest + Path.DirectorySeparatorChar,StringComparison.OrdinalIgnoreCase)) throw new InvalidDataException("Invalid package path.");
                                allowed.Add(path);
                                directories.Add(Path.GetDirectoryName(path));
                                CheckDirectory(root,Path.GetDirectoryName(path));
                                if (File.Exists(path) && (File.GetAttributes(path) & FileAttributes.ReparsePoint) != 0) throw new IOException("Redirected package file.");
                                if (Valid(path, hash)) continue;
                                Directory.CreateDirectory(Path.GetDirectoryName(path));
                                string temp = path + "." + Guid.NewGuid().ToString("N");
                                try {
                                    var entry = archive.GetEntry(name);
                                    if(entry == null || entry.Length != size) throw new InvalidDataException("Unexpected packaged file size.");
                                    using (var input = entry.Open())
                                    using (var file = new FileStream(temp,FileMode.CreateNew,FileAccess.Write,FileShare.None)) {
                                        byte[] buffer = new byte[81920];
                                        long left=size;
                                        while (left>0) {
                                            int count=input.Read(buffer,0,(int)Math.Min(left,buffer.Length));
                                            if(count<=0) throw new EndOfStreamException();
                                            file.Write(buffer,0,count);
                                            left-=count;
                                        }
                                        if(input.ReadByte()!=-1) throw new InvalidDataException("Invalid packaged file length.");
                                    }
                                    if (!Valid(temp,hash)) throw new InvalidDataException("Package verification failed for " + name);
                                    if (File.Exists(path)) File.Replace(temp,path,null); else File.Move(temp,path);
                                } finally { if(File.Exists(temp)) File.Delete(temp); }
                            }
                        }
                        foreach (var dir in directories) {
                            foreach (var path in Directory.EnumerateFiles(dir)) {
                                var ext = Path.GetExtension(path);
                                if ((String.Equals(ext,".dll",StringComparison.OrdinalIgnoreCase) || String.Equals(ext,".exe",StringComparison.OrdinalIgnoreCase)) && !allowed.Contains(path))
                                    throw new IOException("Unexpected executable in the SL Envy runtime: " + Path.GetFileName(path));
                            }
                        }
                    }
                } finally {mutex.ReleaseMutex();}
            }
            Process.Start(new ProcessStartInfo(Path.Combine(dest,"SL-Envy.exe")) { WorkingDirectory=dest, UseShellExecute=false });
            return 0;
        } catch(Exception error) { MessageBox.Show(error.Message,"SL Envy Offline"); return 1; }
    }
}

