// Windows Shell preview contracts:
// https://learn.microsoft.com/windows/win32/shell/building-preview-handlers
// Only this OS adapter uses .NET Framework; all PDF parsing/rasterization stays in Rust.
using System;
using System.Diagnostics;
using System.Drawing;
using System.IO;
using System.Runtime.InteropServices;
using System.Runtime.InteropServices.ComTypes;
using System.Threading;
using Timer = System.Windows.Forms.Timer;

[assembly: ComVisible(false)]

namespace PDFPlusPlus.Preview
{
    [ComVisible(true), StructLayout(LayoutKind.Sequential)]
    public struct Rect { public int Left, Top, Right, Bottom; }

    [ComVisible(true), StructLayout(LayoutKind.Sequential)]
    public struct Msg
    {
        public IntPtr Hwnd;
        public uint Message;
        public UIntPtr WParam;
        public IntPtr LParam;
        public uint Time;
        public int X, Y;
        public uint Private;
    }

    [ComImport, ComVisible(true), Guid("B824B49D-22AC-4161-AC8A-9916E8FA3F7F"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    public interface IInitializeWithStream
    {
        [PreserveSig] int Initialize([MarshalAs(UnmanagedType.Interface)] IStream stream, uint mode);
    }

    [ComImport, ComVisible(true), Guid("8895B1C6-B41F-4C1C-A562-0D564250836F"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    public interface IPreviewHandler
    {
        [PreserveSig] int SetWindow(IntPtr hwnd, ref Rect rect);
        [PreserveSig] int SetRect(ref Rect rect);
        [PreserveSig] int DoPreview();
        [PreserveSig] int Unload();
        [PreserveSig] int SetFocus();
        [PreserveSig] int QueryFocus(out IntPtr hwnd);
        [PreserveSig] int TranslateAccelerator(ref Msg msg);
    }

    [ComImport, ComVisible(true), Guid("00000114-0000-0000-C000-000000000046"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    public interface IOleWindow
    {
        [PreserveSig] int GetWindow(out IntPtr hwnd);
        [PreserveSig] int ContextSensitiveHelp([MarshalAs(UnmanagedType.Bool)] bool enterMode);
    }

    [ComImport, ComVisible(true), Guid("FC4801A3-2BA9-11CF-A229-00AA003D7352"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    public interface IObjectWithSite
    {
        [PreserveSig] int SetSite([MarshalAs(UnmanagedType.IUnknown)] object site);
        [PreserveSig] int GetSite(ref Guid riid, out IntPtr site);
    }

    [ComImport, ComVisible(true), Guid("FEC87AAF-35F9-447A-ADB7-20234491401A"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    internal interface IPreviewHandlerFrame
    {
        // The first slot is deliberately unused (all unhandled accelerators go to the host).
        [PreserveSig] int GetWindowContext(IntPtr info);
        [PreserveSig] int TranslateAccelerator(ref Msg msg);
    }

    internal static class Native
    {
        [DllImport("user32.dll")] internal static extern IntPtr GetFocus();
        [DllImport("user32.dll")] internal static extern IntPtr SetParent(IntPtr child, IntPtr parent);
        [DllImport("user32.dll")] internal static extern bool SetWindowPos(IntPtr hwnd, IntPtr after, int x, int y, int w, int h, uint flags);
    }

    [ComVisible(true)]
    [Guid("40DC2BE5-363A-4E4A-A149-2E913427B109")]
    [ProgId("PDFPlusPlus.PreviewHandler")]
    [ClassInterface(ClassInterfaceType.None)]
    public sealed class Handler : IInitializeWithStream, IPreviewHandler, IOleWindow, IObjectWithSite
    {
        private const int Fail = unchecked((int)0x80004005);
        private const int AlreadyInitialized = unchecked((int)0x800704DF);
        private const int InvalidArgument = unchecked((int)0x80070057);
        private const int NotImplemented = unchecked((int)0x80004001);
        internal const int MaxInput = 128 * 1024 * 1024;
        private IStream stream;
        private object site;
        private IntPtr parent;
        private Rect rect;
        private PreviewPane pane;
        private bool pendingPreview;
        private Timer dispatch;
        private readonly System.Collections.Generic.List<PreviewPane> retiring = new System.Collections.Generic.List<PreviewPane>();

        public int Initialize(IStream source, uint mode)
        {
            if (source == null) return InvalidArgument;
            if (stream != null || pane != null || pendingPreview) return AlreadyInitialized;
            stream = source;
            return 0;
        }

        public int SetWindow(IntPtr hwnd, ref Rect bounds)
        {
            parent = hwnd;
            rect = bounds;
            return Place();
        }

        public int SetRect(ref Rect bounds)
        {
            rect = bounds;
            return Place();
        }

        // Defer window operations until the host's synchronous COM call has returned.
        // Never create/reparent a WinForms HWND while Explorer/Outlook is waiting on us.
        private void Schedule()
        {
            if (dispatch == null)
            {
                dispatch = new Timer { Interval = 15 };
                dispatch.Tick += Dispatch;
            }
            dispatch.Start();
        }

        private int Place()
        {
            try { if (pane != null || pendingPreview) Schedule(); return 0; }
            catch (Exception) { return Fail; }
        }

        public int DoPreview()
        {
            if (parent == IntPtr.Zero || stream == null) return Fail;
            if (pane != null || pendingPreview) return AlreadyInitialized;
            pendingPreview = true;
            try { Schedule(); return 0; }
            catch (Exception) { pendingPreview = false; return Fail; }
        }

        private void Dispatch(object sender, EventArgs args)
        {
            var timer = dispatch;
            dispatch = null;
            if (timer != null) { timer.Stop(); timer.Dispose(); }
            // Release prior windows on the preview apartment, outside Unload.
            var oldPanes = retiring.ToArray();
            retiring.Clear();
            foreach (var old in oldPanes)
                try { old.Dispose(); } catch (Exception) { }

            if (pendingPreview)
            {
                pendingPreview = false;
                IStream source = stream;
                stream = null;
                if (source == null || parent == IntPtr.Zero) return;
                try
                {
                    var current = new PreviewPane(parent);
                    pane = current;
                    current.Place(parent, rect);
                    // The RCW marshals calls across apartments. Keep it alive only in
                    // the asynchronous copy; do not ReleaseComObject while a read is in flight.
                    current.Open(delegate { return ReadStream(source, delegate { return current.Cancelled; }); });
                }
                catch (Exception)
                {
                    var old = pane;
                    pane = null;
                    if (old != null) try { old.Dispose(); } catch (Exception) { }
                }
            }
            else if (pane != null)
            {
                try { pane.Place(parent, rect); } catch (Exception) { }
            }
        }

        private static byte[] ReadStream(IStream input, Func<bool> cancelled)
        {
            // This runs on a managed background thread; the RCW handles COM apartment
            // marshalling. Check cancellation between chunks and never wait here on the UI thread.
            if (cancelled()) throw new OperationCanceledException();
            try { input.Seek(0, 0, IntPtr.Zero); }
            catch (COMException) { /* Sequential streams may not support seek. */ }
            var count = Marshal.AllocCoTaskMem(sizeof(int));
            try
            {
                using (var data = new MemoryStream())
                {
                    var buffer = new byte[65536];
                    while (true)
                    {
                        if (cancelled()) throw new OperationCanceledException();
                        Marshal.WriteInt32(count, 0);
                        input.Read(buffer, buffer.Length, count);
                        int n = Marshal.ReadInt32(count);
                        if (n < 0 || n > buffer.Length) throw new PreviewException("The attachment stream is invalid.");
                        if (n == 0) break;
                        if (data.Length + n > MaxInput) throw new PreviewException("This PDF exceeds the 128 MiB preview limit.");
                        data.Write(buffer, 0, n);
                    }
                    if (data.Length == 0) throw new PreviewException("This PDF is empty.");
                    return data.ToArray();
                }
            }
            finally { Marshal.FreeCoTaskMem(count); }
        }

        public int Unload()
        {
            pendingPreview = false;
            stream = null;
            var old = pane;
            pane = null;
            if (old != null)
            {
                old.CancelPreview();
                retiring.Add(old);
                try { Schedule(); }
                catch (Exception) { /* The surrogate's shutdown will release its window. */ }
            }
            return 0;
        }

        public int SetFocus()
        {
            try { return pane != null && pane.FocusDocument() ? 0 : Fail; }
            catch (Exception) { return Fail; }
        }

        public int QueryFocus(out IntPtr hwnd) { hwnd = Native.GetFocus(); return 0; }

        public int TranslateAccelerator(ref Msg msg)
        {
            try
            {
                if (pane != null && pane.HandleAccelerator(msg)) return 0;
                // Low-integrity hosts forward unhandled keys, including Tab and Escape.
                var frame = site as IPreviewHandlerFrame;
                return frame == null ? 1 : frame.TranslateAccelerator(ref msg);
            }
            catch (Exception) { return 1; }
        }

        public int GetWindow(out IntPtr hwnd)
        {
            hwnd = pane != null && pane.IsHandleCreated ? pane.Handle : IntPtr.Zero;
            return hwnd == IntPtr.Zero ? Fail : 0;
        }

        public int ContextSensitiveHelp(bool enterMode) { return NotImplemented; }

        public int SetSite(object value)
        {
            site = value;
            return 0;
        }

        public int GetSite(ref Guid iid, out IntPtr result)
        {
            result = IntPtr.Zero;
            if (site == null) return Fail;
            IntPtr unknown = Marshal.GetIUnknownForObject(site);
            try { return Marshal.QueryInterface(unknown, ref iid, out result); }
            finally { Marshal.Release(unknown); }
        }
    }

    internal sealed class PreviewException : Exception
    {
        public PreviewException(string message) : base(message) { }
    }

    internal sealed class Raster
    {
        internal int Width, Height;
        internal byte[] Bytes;
        internal bool Partial;
    }

    // Only the installed sibling executable is started. No document paths, arguments,
    // network requests, temporary PDF files, passwords or external programs are accepted.
    internal sealed class Worker : IDisposable
    {
        private readonly Process process;
        private readonly BinaryReader reader;
        private readonly BinaryWriter writer;
        private int disposed;

        internal Worker()
        {
            string folder = Path.GetDirectoryName(typeof(Handler).Assembly.Location);
            process = new Process();
            process.StartInfo = new ProcessStartInfo
            {
                FileName = Path.Combine(folder, "pdfplusplus-preview-worker.exe"),
                WorkingDirectory = folder,
                UseShellExecute = false,
                CreateNoWindow = true,
                RedirectStandardInput = true,
                RedirectStandardOutput = true,
                RedirectStandardError = true
            };
            try
            {
                process.Start();
                process.ErrorDataReceived += delegate { }; // Drain stderr without recording attachment data.
                process.BeginErrorReadLine();
                reader = new BinaryReader(process.StandardOutput.BaseStream);
                writer = new BinaryWriter(process.StandardInput.BaseStream);
            }
            catch { Kill(); process.Dispose(); throw; }
        }

        private void Kill()
        {
            try { if (!process.HasExited) process.Kill(); }
            catch (Exception) { }
        }

        private T Deadline<T>(Func<T> action)
        {
            if (Volatile.Read(ref disposed) != 0) throw new ObjectDisposedException("preview worker");
            using (var timeout = new System.Threading.Timer(delegate { Kill(); }, null, 30000, Timeout.Infinite))
            {
                return action();
            }
        }

        internal SizeF[] Open(byte[] bytes)
        {
            return Deadline(delegate
            {
                writer.Write(new byte[] { 80, 86, 80, 49 }); // PVP1
                writer.Write((uint)bytes.Length);
                writer.Write(bytes);
                writer.Flush();
                uint status = reader.ReadUInt32();
                if (status == 1) throw new PreviewException("This PDF is password-protected. Open it in PDF++ to view it.");
                if (status == 3) throw new PreviewException("This PDF exceeds the preview limits. Open it in PDF++ to view it.");
                if (status != 0) throw new PreviewException("This PDF could not be opened for preview.");
                uint count = reader.ReadUInt32();
                if (count == 0 || count > 10000) throw new PreviewException("The PDF page count is outside preview limits.");
                var pages = new SizeF[(int)count];
                for (int i = 0; i < pages.Length; i++)
                {
                    float w = reader.ReadSingle(), h = reader.ReadSingle();
                    if (Single.IsNaN(w) || Single.IsNaN(h) || Single.IsInfinity(w) || Single.IsInfinity(h) || w <= 0 || h <= 0)
                        throw new PreviewException("A PDF page has invalid dimensions.");
                    pages[i] = new SizeF(w, h);
                }
                return pages;
            });
        }

        internal Raster Render(int page, int width)
        {
            return Deadline(delegate
            {
                writer.Write((uint)page);
                writer.Write((uint)Math.Max(1, Math.Min(4096, width)));
                writer.Flush();
                uint status = reader.ReadUInt32();
                if (status != 0 && status != 4) return null; // Per-page failure; the next page can still render.
                uint w = reader.ReadUInt32(), h = reader.ReadUInt32();
                if (w == 0 || h == 0 || w > 4096 || h > 4096 || (ulong)w * h > 8000000)
                    throw new PreviewException("The preview returned an invalid raster.");
                int length = checked((int)(w * h * 4));
                byte[] bytes = reader.ReadBytes(length);
                if (bytes.Length != length) throw new EndOfStreamException();
                return new Raster { Width = (int)w, Height = (int)h, Bytes = bytes, Partial = status == 4 };
            });
        }

        public void Dispose()
        {
            if (Interlocked.Exchange(ref disposed, 1) != 0) return;
            Kill();
            // Killing the child closes its pipe ends and unblocks an outstanding read/write.
            try { reader.Dispose(); } catch (Exception) { }
            try { writer.Dispose(); } catch (Exception) { }
            process.Dispose();
        }
    }
}
