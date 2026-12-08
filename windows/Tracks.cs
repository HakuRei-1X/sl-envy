using System;
using System.Drawing;
using System.IO;
using System.Runtime.Serialization;
using System.Runtime.Serialization.Json;
using System.Text;
using System.Windows.Forms;

[DataContract]
internal sealed class TrackSettings {
    [DataMember] public bool show_video, show_audio, show_lyrics, show_images, show_adjustments;
    [DataMember] public bool mute_video, mute_audio, lock_lyrics;
    [DataMember] public int lane_height;
}

internal sealed class GlassButton : Button {
    private readonly Timer fade = new Timer { Interval = 16 };
    private float light;
    private bool hovering;
    private Point cursor;
    public bool Primary { get; set; }

    public GlassButton() {
        SetStyle(ControlStyles.UserPaint | ControlStyles.AllPaintingInWmPaint
            | ControlStyles.OptimizedDoubleBuffer | ControlStyles.ResizeRedraw, true);
        FlatStyle = FlatStyle.Flat;
        BackColor = Color.FromArgb(26,26,33);
        AutoSize = true;
        MinimumSize = new Size(80, 34);
        Margin = new Padding(4);
        fade.Tick += delegate {
            float target = hovering ? 1 : 0;
            light += (target - light) * 0.25f;
            if (Math.Abs(target - light) < 0.01f) { light = target; fade.Stop(); }
            Invalidate();
        };
    }

    protected override void OnMouseMove(MouseEventArgs e) {
        cursor = e.Location; hovering = true; fade.Start(); Invalidate();
        base.OnMouseMove(e);
    }
    protected override void OnMouseLeave(EventArgs e) {
        hovering = false; fade.Start(); base.OnMouseLeave(e);
    }
    protected override void OnGotFocus(EventArgs e) { base.OnGotFocus(e); Invalidate(); }
    protected override void OnLostFocus(EventArgs e) { base.OnLostFocus(e); Invalidate(); }
    protected override void Dispose(bool disposing) { if (disposing) fade.Dispose(); base.Dispose(disposing); }

    protected override void OnPaint(PaintEventArgs e) {
        var g = e.Graphics;
        g.SmoothingMode = System.Drawing.Drawing2D.SmoothingMode.AntiAlias;
        var bounds = new RectangleF(0.5f, 0.5f, Width - 1, Height - 1);
        using (var outline = new System.Drawing.Drawing2D.GraphicsPath()) {
            const float diameter = 18;
            outline.AddArc(bounds.Left,bounds.Top,diameter,diameter,180,90);
            outline.AddArc(bounds.Right-diameter,bounds.Top,diameter,diameter,270,90);
            outline.AddArc(bounds.Right-diameter,bounds.Bottom-diameter,diameter,diameter,0,90);
            outline.AddArc(bounds.Left,bounds.Bottom-diameter,diameter,diameter,90,90);
            outline.CloseFigure();
            using (var fill = new System.Drawing.Drawing2D.LinearGradientBrush(bounds,
                Primary ? Color.FromArgb(170,20,20,20) : Color.FromArgb(155,20,20,20),
                Color.FromArgb(180,12,12,12),90f)) g.FillPath(fill,outline);
            var saved = g.Save();
            g.SetClip(outline);
            var reflection = new RectangleF(2,2,Width-4,(Height-4)*0.48f);
            using (var shine = new System.Drawing.Drawing2D.LinearGradientBrush(reflection,
                Color.FromArgb(30,245,245,245),Color.FromArgb(0,245,245,245),90f))
                g.FillRectangle(shine,reflection);
            if (light > 0.01f && Enabled) {
                using (var ellipse = new System.Drawing.Drawing2D.GraphicsPath()) {
                    ellipse.AddEllipse(cursor.X-65,cursor.Y-65,130,130);
                    using (var glow = new System.Drawing.Drawing2D.PathGradientBrush(ellipse)) {
                        glow.CenterPoint = cursor;
                        glow.CenterColor = Color.FromArgb((int)(48*light),245,245,245);
                        glow.SurroundColors = new[] {Color.FromArgb(0,245,245,245)};
                        g.FillPath(glow,ellipse);
                    }
                }
            }
            g.Restore(saved);
            using (var edge = new Pen(Focused || hovering || Primary
                ? Color.FromArgb(160,218,186,248) : Color.FromArgb(75,220,198,244)))
                g.DrawPath(edge,outline);
            using (var rim = new Pen(Color.FromArgb(110,245,245,245),0.8f))
                g.DrawLine(rim,9,1.5f,Width-9,1.5f);
        }
        TextRenderer.DrawText(g,Text,Font,ClientRectangle,
            Enabled ? ForeColor : SystemColors.GrayText,
            TextFormatFlags.HorizontalCenter | TextFormatFlags.VerticalCenter | TextFormatFlags.EndEllipsis);
        if (Focused) ControlPaint.DrawFocusRectangle(g,Rectangle.Inflate(ClientRectangle,-5,-5),ForeColor,BackColor);
    }
}

internal sealed class Tracks : Form {
    private readonly CheckBox[] shown = new CheckBox[5];
    private readonly CheckBox[] muted = new CheckBox[2];
    private readonly CheckBox lockLyrics;
    private readonly NumericUpDown height = new NumericUpDown();
    private static readonly string[] names = {"Video", "Audio", "Lyrics", "Images", "Adjustments"};

    private sealed class DialogOwner : IWin32Window {
        public IntPtr Handle { get; private set; }
        public DialogOwner(long handle) { Handle = new IntPtr(handle); }
    }

    private static CheckBox Toggle(string label, bool value) {
        var check = new CheckBox { Checked = value, AccessibleName = label,
            AutoSize = true, Anchor = AnchorStyles.Left, FlatStyle = FlatStyle.Flat };
        check.FlatAppearance.CheckedBackColor = Color.FromArgb(94,70,124);
        check.FlatAppearance.BorderColor = Color.FromArgb(155,129,184);
        return check;
    }

    private Tracks(TrackSettings s) {
        Text = "Sl-Envy · Tracks";
        Font = new Font("Segoe UI", 10);
        AutoScaleMode = AutoScaleMode.Font;
        BackColor = Color.FromArgb(26, 26, 33);
        ForeColor = Color.FromArgb(244, 242, 248);
        FormBorderStyle = FormBorderStyle.FixedDialog;
        MaximizeBox = MinimizeBox = false;
        StartPosition = FormStartPosition.CenterParent;
        ShowInTaskbar = false;
        AutoSize = true;
        AutoSizeMode = AutoSizeMode.GrowAndShrink;

        var grid = new TableLayoutPanel { Padding = new Padding(16), AutoSize = true, ColumnCount = 3, RowCount = 9, Dock = DockStyle.Fill };
        grid.ColumnStyles.Add(new ColumnStyle(SizeType.AutoSize));
        grid.ColumnStyles.Add(new ColumnStyle(SizeType.Absolute, 64));
        grid.ColumnStyles.Add(new ColumnStyle(SizeType.Absolute, 64));
        Controls.Add(grid);
        grid.Controls.Add(LabelFor("Track"), 0, 0);
        grid.Controls.Add(LabelFor("Show"), 1, 0);
        grid.Controls.Add(LabelFor("Mute"), 2, 0);
        bool[] values = {s.show_video,s.show_audio,s.show_lyrics,s.show_images,s.show_adjustments};
        for (int i = 0; i < names.Length; i++) {
            grid.Controls.Add(LabelFor(names[i]), 0, i + 1);
            shown[i] = Toggle("Show " + names[i], values[i]);
            grid.Controls.Add(shown[i], 1, i + 1);
            if (i < muted.Length) {
                muted[i] = Toggle("Mute " + names[i], i == 0 ? s.mute_video : s.mute_audio);
                grid.Controls.Add(muted[i], 2, i + 1);
            }
        }

        grid.Controls.Add(LabelFor("Video lane height"), 0, 6);
        height.AccessibleName = "Video lane height";
        height.BackColor = Color.FromArgb(40, 40, 52);
        height.ForeColor = ForeColor;
        height.Minimum = 112;
        height.Maximum = 280;
        height.Value = Math.Max(112, Math.Min(280, s.lane_height));
        grid.Controls.Add(height, 1, 6);
        grid.SetColumnSpan(height, 2);

        lockLyrics = Toggle("Lock lyrics", s.lock_lyrics);
        lockLyrics.Text = "Lock lyrics";
        grid.Controls.Add(lockLyrics, 0, 7);
        grid.SetColumnSpan(lockLyrics,3);

        var actions = new FlowLayoutPanel { AutoSize = true, FlowDirection = FlowDirection.RightToLeft, Dock = DockStyle.Fill, Padding = new Padding(0,8,0,0) };
        var apply = new GlassButton { Text = "Apply", DialogResult = DialogResult.OK, ForeColor = ForeColor, Primary = true };
        var cancel = new GlassButton { Text = "Cancel", DialogResult = DialogResult.Cancel, ForeColor = ForeColor };
        actions.Controls.Add(apply); actions.Controls.Add(cancel);
        grid.Controls.Add(actions,0,8); grid.SetColumnSpan(actions,3);
        AcceptButton = apply; CancelButton = cancel;
    }

    private static Label LabelFor(string label) {
        return new Label { Text = label, AutoSize = true, Margin = new Padding(3,6,12,6), Anchor = AnchorStyles.Left };
    }

    private TrackSettings Settings() {
        return new TrackSettings {
            show_video=shown[0].Checked, show_audio=shown[1].Checked, show_lyrics=shown[2].Checked,
            show_images=shown[3].Checked, show_adjustments=shown[4].Checked,
            lock_lyrics=lockLyrics.Checked, mute_video=muted[0].Checked, mute_audio=muted[1].Checked, lane_height=(int)height.Value
        };
    }

    [STAThread]
    private static int Main(string[] args) {
        long owner;
        if (args.Length != 2 || !long.TryParse(args[0],out owner)) return 2;
        try {
            var json = new DataContractJsonSerializer(typeof(TrackSettings));
            TrackSettings settings;
            using (var input = new MemoryStream(Encoding.UTF8.GetBytes(args[1])))
                settings = (TrackSettings)json.ReadObject(input);
            Application.EnableVisualStyles();
            Application.SetCompatibleTextRenderingDefault(false);
            using (var dialog = new Tracks(settings)) {
                var result = owner == 0 ? dialog.ShowDialog() : dialog.ShowDialog(new DialogOwner(owner));
                if (result == DialogResult.OK)
                    using (var output = Console.OpenStandardOutput()) json.WriteObject(output,dialog.Settings());
            }
            return 0;
        } catch (Exception e) {
            Console.Error.WriteLine(e.Message);
            return 1;
        }
    }
}

