using System;
using System.Collections.Generic;
using System.Drawing;
using System.Drawing.Imaging;
using System.Runtime.InteropServices;
using System.Threading.Tasks;
using System.Windows.Forms;

namespace PDFPlusPlus.Preview
{
    // A virtual, continuous page canvas: only visible pages are requested and each
    // render is keyed to its layout generation. Scrollbars are native controls.
    internal sealed class PreviewPane : UserControl
    {
        private const int Gap = 12;
        private const long CacheBudget = 96L * 1024 * 1024;
        // Do not accumulate stuck COM stream readers if the host stops responding.
        private static readonly System.Threading.SemaphoreSlim LoadSlots = new System.Threading.SemaphoreSlim(2);
        private IntPtr parent;
        private readonly Canvas canvas;
        private readonly VScrollBar vertical;
        private readonly HScrollBar horizontal;
        private readonly ContextMenuStrip menu;
        private readonly Dictionary<int, Bitmap> cache = new Dictionary<int, Bitmap>();
        private readonly HashSet<int> failed = new HashSet<int>();
        private readonly HashSet<int> partial = new HashSet<int>();
        private long cacheBytes;
        private SizeF[] geometry = new SizeF[0];
        private Rectangle[] pages = new Rectangle[0];
        private volatile Worker worker;
        private readonly object workerGate = new object();
        private bool busy, layingOut;
        private volatile bool closed;
        private bool resourcesDisposed;
        private Timer loadTimer;
        internal bool Cancelled { get { return closed; } }
        private int generation, contentWidth, contentHeight;
        private double zoom = 1;
        private string message = "Loading PDF preview...";

        internal PreviewPane(IntPtr owner)
        {
            parent = owner;
            AccessibleName = "PDF++ preview";
            AccessibleDescription = "Read-only PDF. Scroll to navigate; Control plus or minus zooms; Control zero fits width.";
            BackColor = SystemColors.Control;
            canvas = new Canvas(this) { Dock = DockStyle.Fill, TabStop = true, AccessibleName = "PDF document preview" };
            vertical = new VScrollBar { Dock = DockStyle.Right, TabStop = false, AccessibleName = "Vertical page scroll" };
            horizontal = new HScrollBar { Dock = DockStyle.Bottom, TabStop = false, AccessibleName = "Horizontal page scroll" };
            Controls.Add(canvas);
            Controls.Add(vertical);
            Controls.Add(horizontal);
            vertical.ValueChanged += delegate { ViewChanged(); };
            horizontal.ValueChanged += delegate { ViewChanged(); };
            canvas.SizeChanged += delegate { LayoutPages(); };
            menu = new ContextMenuStrip();
            menu.Items.Add("Fit to width", null, delegate { ChangeZoom(1); });
            menu.Items.Add("Zoom in", null, delegate { ChangeZoom(zoom * 1.25); });
            menu.Items.Add("Zoom out", null, delegate { ChangeZoom(zoom / 1.25); });
            canvas.ContextMenuStrip = menu;
        }

        protected override CreateParams CreateParams
        {
            get
            {
                var p = base.CreateParams;
                p.Parent = parent;
                p.Style = (p.Style & ~unchecked((int)0x80000000)) | 0x40000000; // WS_CHILD, not WS_POPUP
                p.ExStyle |= 0x00000004; // WS_EX_NOPARENTNOTIFY: avoid synchronous parent notifications on creation/destruction.
                return p;
            }
        }

        internal void Place(IntPtr owner, Rect bounds)
        {
            if (owner == IntPtr.Zero) return;
            if (parent != owner && IsHandleCreated) Native.SetParent(Handle, owner);
            parent = owner;
            // No focus activation; the host owns keyboard focus until SetFocus.
            Native.SetWindowPos(Handle, IntPtr.Zero, bounds.Left, bounds.Top,
                (int)Math.Max(0, Math.Min(Int32.MaxValue, (long)bounds.Right - bounds.Left)),
                (int)Math.Max(0, Math.Min(Int32.MaxValue, (long)bounds.Bottom - bounds.Top)), 0x4054);
        }

        internal bool FocusDocument() { return canvas.Focus(); }

        private void Post(Action callback)
        {
            if (closed || IsDisposed || !IsHandleCreated) return;
            try { BeginInvoke((MethodInvoker)delegate { if (!closed) callback(); }); }
            catch (InvalidOperationException) { /* The host unloaded us. */ }
        }

        internal void Open(Func<byte[]> read)
        {
            if (closed) return;
            busy = true;
            loadTimer = new Timer { Interval = 30000 };
            loadTimer.Tick += delegate
            {
                CancelPreview();
                ShowError("The PDF preview timed out. Open the PDF in PDF++ to view it.");
            };
            loadTimer.Start();
            Task.Run(delegate
            {
                if (!LoadSlots.Wait(0)) throw new PreviewException("The preview reader is busy. Try again later.");
                try
                {
                    byte[] bytes = read();
                    if (closed) throw new OperationCanceledException();
                    Worker current = new Worker();
                    lock (workerGate)
                    {
                        if (!closed) worker = current;
                    }
                    // If Unload raced with process creation, the new process still gets cleaned up.
                    if (closed)
                    {
                        current.Dispose();
                        throw new OperationCanceledException();
                    }
                    return current.Open(bytes);
                }
                finally { LoadSlots.Release(); }
            }).ContinueWith(task =>
            {
                Exception error = task.IsFaulted ? task.Exception.GetBaseException() : null;
                Post(delegate
                {
                    StopLoadTimer();
                    busy = false;
                    if (error != null || task.IsCanceled)
                    {
                        ShowError(error is PreviewException ? error.Message : "The PDF preview could not be opened or timed out.");
                        return;
                    }
                    geometry = task.Result;
                    message = null;
                    LayoutPages();
                });
            });
        }

        private void StopWorker()
        {
            Worker old;
            lock (workerGate)
            {
                old = worker;
                worker = null;
            }
            // Process kill / pipe disposal can block if another thread is reading or writing.
            // No COM callback or preview UI thread should wait for that cleanup.
            if (old != null) Task.Run(delegate { try { old.Dispose(); } catch (Exception) { } });
        }

        private void StopLoadTimer()
        {
            var timer = loadTimer;
            loadTimer = null;
            if (timer != null) { timer.Stop(); timer.Dispose(); }
        }

        internal void CancelPreview()
        {
            closed = true;
            StopLoadTimer();
            StopWorker();
        }

        internal void ShowError(string error)
        {
            message = error;
            geometry = new SizeF[0];
            pages = new Rectangle[0];
            StopWorker();
            ClearCache();
            canvas.AccessibleDescription = error;
            canvas.Invalidate();
            canvas.AccessibilityNotifyClientsPublic(AccessibleEvents.DescriptionChange);
        }

        private static int ScrollMax(ScrollBar bar)
        {
            return Math.Max(0, bar.Maximum - bar.LargeChange + 1);
        }

        private static void Configure(ScrollBar bar, int content, int viewport, int value)
        {
            bar.LargeChange = Math.Max(1, viewport);
            bar.SmallChange = Math.Max(16, viewport / 10);
            bar.Maximum = Math.Max(0, content - 1);
            bar.Value = Math.Max(0, Math.Min(value, ScrollMax(bar)));
            bar.Enabled = ScrollMax(bar) > 0;
        }

        private int FirstVisible(int y)
        {
            int low = 0, high = pages.Length;
            while (low < high)
            {
                int mid = low + (high - low) / 2;
                if (pages[mid].Bottom <= y) low = mid + 1;
                else high = mid;
            }
            return low;
        }

        private void LayoutPages()
        {
            if (closed || layingOut || canvas == null || canvas.Width <= 0 || canvas.Height <= 0) return;
            layingOut = true;
            try
            {
                int first = Math.Min(pages.Length - 1, FirstVisible(vertical.Value));
                double pageOffset = first < 0 ? 0 : (double)(vertical.Value - pages[first].Top) / Math.Max(1, pages[first].Height);
                double horizontalCenter = contentWidth == 0 ? .5 : (horizontal.Value + canvas.Width / 2.0) / contentWidth;
                generation++;
                ClearCache();
                pages = new Rectangle[geometry.Length];
                double maxWidth = 1;
                foreach (SizeF p in geometry) maxWidth = Math.Max(maxWidth, p.Width);
                double scale = Math.Max(1, canvas.Width - 2 * Gap) * zoom / maxWidth;
                contentWidth = canvas.Width;
                int y = Gap;
                for (int i = 0; i < pages.Length; i++)
                {
                    double s = Math.Min(scale, 16000.0 / Math.Max(geometry[i].Width, geometry[i].Height));
                    int w = Math.Max(1, (int)Math.Round(geometry[i].Width * s));
                    int h = Math.Max(1, (int)Math.Round(geometry[i].Height * s));
                    pages[i] = new Rectangle(0, y, w, h);
                    contentWidth = Math.Max(contentWidth, w + Gap * 2);
                    y += h + Gap;
                }
                for (int i = 0; i < pages.Length; i++) pages[i].X = (contentWidth - pages[i].Width) / 2;
                contentHeight = y;
                int target = first < 0 || pages.Length == 0 ? 0 :
                    pages[first].Top + (int)(pageOffset * pages[first].Height);
                Configure(vertical, contentHeight, canvas.Height, target);
                Configure(horizontal, contentWidth, canvas.Width, (int)(horizontalCenter * contentWidth - canvas.Width / 2.0));
            }
            finally { layingOut = false; }
            ViewChanged();
        }

        private void ChangeZoom(double value)
        {
            if (geometry.Length == 0) return;
            value = Math.Max(.5, Math.Min(4, value));
            if (Math.Abs(value - zoom) < .001) return;
            zoom = value;
            LayoutPages();
        }

        private void ScrollTo(int x, int y)
        {
            horizontal.Value = Math.Max(0, Math.Min(ScrollMax(horizontal), x));
            vertical.Value = Math.Max(0, Math.Min(ScrollMax(vertical), y));
        }

        private bool Navigate(Keys key)
        {
            int x = horizontal.Value, y = vertical.Value;
            Keys modifiers = key & Keys.Modifiers;
            Keys code = key & Keys.KeyCode;
            if (modifiers == Keys.Control || modifiers == (Keys.Control | Keys.Shift))
            {
                switch (code)
                {
                    case Keys.Add: case Keys.Oemplus: ChangeZoom(zoom * 1.25); return true;
                    case Keys.Subtract: case Keys.OemMinus: ChangeZoom(zoom / 1.25); return true;
                    case Keys.D0: case Keys.NumPad0: ChangeZoom(1); return true;
                    case Keys.Home: ScrollTo(0, 0); return true;
                    case Keys.End: ScrollTo(x, ScrollMax(vertical)); return true;
                }
                return false;
            }
            if (modifiers != Keys.None) return false;
            switch (code)
            {
                case Keys.Up: y -= 48; break;
                case Keys.Down: y += 48; break;
                case Keys.Left: x -= 48; break;
                case Keys.Right: x += 48; break;
                case Keys.PageUp: y -= Math.Max(1, canvas.Height - Gap); break;
                case Keys.PageDown: case Keys.Space: y += Math.Max(1, canvas.Height - Gap); break;
                case Keys.Home: y = 0; break;
                case Keys.End: y = ScrollMax(vertical); break;
                default: return false;
            }
            ScrollTo(x, y);
            return true;
        }

        internal bool HandleAccelerator(Msg msg)
        {
            if (msg.Message != 0x100 || !ContainsFocus) return false; // WM_KEYDOWN
            Keys key = (Keys)(int)msg.WParam.ToUInt64() | Control.ModifierKeys;
            return Navigate(key);
        }

        private void Wheel(MouseEventArgs e)
        {
            if ((Control.ModifierKeys & Keys.Control) != 0)
                ChangeZoom(zoom * Math.Pow(1.25, e.Delta / 120.0));
            else if ((Control.ModifierKeys & Keys.Shift) != 0)
                ScrollTo(horizontal.Value - e.Delta, vertical.Value);
            else ScrollTo(horizontal.Value, vertical.Value - e.Delta);
        }

        private bool VisiblePage(int index)
        {
            return index >= 0 && index < pages.Length && pages[index].Bottom > vertical.Value &&
                pages[index].Top < vertical.Value + canvas.Height;
        }

        private void ViewChanged()
        {
            if (layingOut || closed || canvas == null) return;
            // Retain the visible pages and at most a one-page margin, releasing the rest.
            int first = FirstVisible(vertical.Value);
            int last = FirstVisible(vertical.Value + canvas.Height);
            var remove = new List<int>();
            foreach (int index in cache.Keys)
                if (index < first - 1 || index > last + 1) remove.Add(index);
            foreach (int index in remove) RemoveBitmap(index);
            canvas.Invalidate();
            if (pages.Length > 0)
                canvas.AccessibleDescription = String.Format("Page {0} of {1}. Read-only preview, {2:0}% of fit width.", Math.Min(first + 1, pages.Length), pages.Length, zoom * 100);
            RequestVisible();
        }

        private void RemoveBitmap(int page)
        {
            Bitmap bitmap;
            if (!cache.TryGetValue(page, out bitmap)) return;
            cacheBytes -= (long)bitmap.Width * bitmap.Height * 4;
            cache.Remove(page);
            partial.Remove(page);
            bitmap.Dispose();
        }

        private void ClearCache()
        {
            foreach (Bitmap bitmap in cache.Values) bitmap.Dispose();
            cache.Clear();
            cacheBytes = 0;
            failed.Clear();
            partial.Clear();
        }

        private void RequestVisible()
        {
            Worker current = worker;
            if (closed || busy || current == null || pages.Length == 0) return;
            int page = FirstVisible(vertical.Value);
            while (VisiblePage(page) && (cache.ContainsKey(page) || failed.Contains(page))) page++;
            if (!VisiblePage(page)) return;
            // Keep memory bounded even for several unusually tall pages in a large pane.
            if (cacheBytes > CacheBudget - 32000000L)
            {
                var remove = new List<int>();
                foreach (int index in cache.Keys) if (!VisiblePage(index)) remove.Add(index);
                foreach (int index in remove) RemoveBitmap(index);
                if (cacheBytes > CacheBudget - 32000000L) return;
            }
            int requestPage = page, requestWidth = pages[page].Width, requestGeneration = generation;
            busy = true;
            Task.Run(delegate { return current.Render(requestPage, requestWidth); }).ContinueWith(task =>
            {
                Exception error = task.IsFaulted ? task.Exception.GetBaseException() : null;
                Post(delegate
                {
                    busy = false;
                    if (error != null || task.IsCanceled)
                    {
                        ShowError("The PDF preview renderer stopped or timed out. Open the PDF in PDF++ to view it.");
                        return;
                    }
                    if (generation == requestGeneration && VisiblePage(requestPage))
                    {
                        try
                        {
                            Raster raster = task.Result;
                            if (raster == null) failed.Add(requestPage);
                            else
                            {
                                Bitmap bitmap = MakeBitmap(raster);
                                cache.Add(requestPage, bitmap);
                                cacheBytes += (long)bitmap.Width * bitmap.Height * 4;
                                if (raster.Partial) partial.Add(requestPage);
                            }
                        }
                        catch (Exception) { failed.Add(requestPage); }
                    }
                    canvas.Invalidate();
                    RequestVisible();
                });
            });
        }

        private static Bitmap MakeBitmap(Raster raster)
        {
            var bitmap = new Bitmap(raster.Width, raster.Height, PixelFormat.Format32bppPArgb);
            try
            {
                var bits = bitmap.LockBits(new Rectangle(0, 0, raster.Width, raster.Height), ImageLockMode.WriteOnly, bitmap.PixelFormat);
                try
                {
                    int row = raster.Width * 4;
                    for (int y = 0; y < raster.Height; y++)
                        Marshal.Copy(raster.Bytes, y * row, IntPtr.Add(bits.Scan0, y * bits.Stride), row);
                }
                finally { bitmap.UnlockBits(bits); }
                return bitmap;
            }
            catch { bitmap.Dispose(); throw; }
        }

        private void PaintPages(Graphics graphics)
        {
            graphics.Clear(SystemColors.ControlDark);
            if (message != null)
            {
                TextRenderer.DrawText(graphics, message, canvas.Font, Rectangle.Inflate(canvas.ClientRectangle, -12, -12),
                    SystemColors.WindowText, SystemColors.Window, TextFormatFlags.HorizontalCenter | TextFormatFlags.VerticalCenter | TextFormatFlags.WordBreak);
                return;
            }
            int first = FirstVisible(vertical.Value);
            for (int i = first; VisiblePage(i); i++)
            {
                Rectangle destination = pages[i];
                destination.Offset(-horizontal.Value, -vertical.Value);
                graphics.FillRectangle(Brushes.White, destination);
                Bitmap bitmap;
                if (cache.TryGetValue(i, out bitmap))
                {
                    graphics.DrawImage(bitmap, destination);
                    if (partial.Contains(i))
                        TextRenderer.DrawText(graphics, "Preview may be incomplete", canvas.Font, destination,
                            Color.Black, Color.White, TextFormatFlags.HorizontalCenter | TextFormatFlags.Top);
                }
                else TextRenderer.DrawText(graphics, failed.Contains(i) ? "This page could not be rendered." : "Loading page " + (i + 1),
                    canvas.Font, destination, Color.Black, TextFormatFlags.HorizontalCenter | TextFormatFlags.VerticalCenter | TextFormatFlags.WordBreak);
                graphics.DrawRectangle(SystemPens.ControlDarkDark, destination);
            }
            if (canvas.Focused) ControlPaint.DrawFocusRectangle(graphics, Rectangle.Inflate(canvas.ClientRectangle, -1, -1));
        }

        protected override void Dispose(bool disposing)
        {
            if (disposing && !resourcesDisposed)
            {
                resourcesDisposed = true;
                CancelPreview();
                ClearCache();
                menu.Dispose();
            }
            base.Dispose(disposing);
        }

        private sealed class Canvas : Control
        {
            private readonly PreviewPane owner;
            private Point drag;
            private bool dragging;
            internal Canvas(PreviewPane owner)
            {
                this.owner = owner;
                SetStyle(ControlStyles.AllPaintingInWmPaint | ControlStyles.UserPaint | ControlStyles.OptimizedDoubleBuffer |
                    ControlStyles.Selectable | ControlStyles.ResizeRedraw, true);
                AccessibleRole = System.Windows.Forms.AccessibleRole.Pane;
            }
            internal void AccessibilityNotifyClientsPublic(AccessibleEvents e) { AccessibilityNotifyClients(e, -1); }
            protected override void OnPaint(PaintEventArgs e) { owner.PaintPages(e.Graphics); }
            protected override void OnMouseWheel(MouseEventArgs e) { owner.Wheel(e); }
            protected override bool IsInputKey(Keys keyData)
            {
                switch (keyData & Keys.KeyCode)
                {
                    case Keys.Up: case Keys.Down: case Keys.Left: case Keys.Right:
                    case Keys.PageUp: case Keys.PageDown: case Keys.Home: case Keys.End: return true;
                    default: return base.IsInputKey(keyData);
                }
            }
            protected override void OnKeyDown(KeyEventArgs e)
            {
                if (owner.Navigate(e.KeyData)) { e.Handled = true; e.SuppressKeyPress = true; }
                else base.OnKeyDown(e);
            }
            protected override void OnMouseDown(MouseEventArgs e)
            {
                base.OnMouseDown(e);
                Focus();
                if (e.Button == MouseButtons.Left) { drag = e.Location; dragging = true; Capture = true; Cursor = Cursors.Hand; }
            }
            protected override void OnMouseMove(MouseEventArgs e)
            {
                if (dragging)
                {
                    owner.ScrollTo(owner.horizontal.Value + drag.X - e.X, owner.vertical.Value + drag.Y - e.Y);
                    drag = e.Location;
                }
            }
            protected override void OnMouseUp(MouseEventArgs e) { base.OnMouseUp(e); if (dragging) Capture = false; }
            protected override void OnMouseCaptureChanged(EventArgs e) { dragging = false; Cursor = Cursors.Default; base.OnMouseCaptureChanged(e); }
            protected override void OnGotFocus(EventArgs e) { base.OnGotFocus(e); Invalidate(); }
            protected override void OnLostFocus(EventArgs e) { base.OnLostFocus(e); Invalidate(); }
        }
    }
}
