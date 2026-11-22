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
        return new CheckBox { Checked = value, AccessibleName = label, AutoSize = true, Anchor = AnchorStyles.Left };
    }

    private Tracks(TrackSettings s) {
        Text = "Sl-Envy · Tracks";
        Font = new Font("Segoe UI", 10);
        AutoScaleMode = AutoScaleMode.Font;
        BackColor = Color.FromArgb(28, 26, 32);
        ForeColor = Color.WhiteSmoke;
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
        var apply = new Button { Text = "Apply", DialogResult = DialogResult.OK, AutoSize = true, FlatStyle = FlatStyle.Flat, ForeColor = Color.WhiteSmoke, BackColor = Color.FromArgb(96,72,146) };
        var cancel = new Button { Text = "Cancel", DialogResult = DialogResult.Cancel, AutoSize = true, FlatStyle = FlatStyle.Flat, ForeColor = Color.WhiteSmoke, BackColor = Color.FromArgb(52,49,58) };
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
