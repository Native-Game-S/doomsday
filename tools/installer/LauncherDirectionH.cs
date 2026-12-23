using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Globalization;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Input;
using System.Windows.Interop;
using System.Windows.Media;
using System.Windows.Media.Animation;
using System.Windows.Media.Effects;
using System.Windows.Media.Imaging;
using System.Windows.Shapes;

namespace GTA6Launcher {
    internal enum LauncherTab {
        Home = 0,
        Config = 1,
        Log = 2
    }

    internal enum UiSemanticTone {
        Neutral = 0,
        Success = 1,
        Info = 2,
        Warning = 3,
        Error = 4
    }

    internal sealed partial class LauncherForm {
        internal const int WindowLogicalWidth = 960;
        internal const int WindowLogicalHeight = 580;

        // Direction H — Doomsday Eclipse Palette (strictly restrained obsidian + emerald + brushed titanium)
        private static readonly Color ColVoid = Color.FromRgb(4, 7, 6);
        private static readonly Color ColEclipseDisc = Color.FromRgb(3, 6, 5);
        private static readonly Color ColEmeraldDeep = Color.FromRgb(11, 61, 44);
        private static readonly Color ColEmeraldMid = Color.FromRgb(20, 140, 94);
        private static readonly Color ColEmeraldBright = Color.FromRgb(44, 230, 155);
        private static readonly Color ColEmeraldPale = Color.FromRgb(184, 245, 220);
        private static readonly Color ColPlat1 = Color.FromRgb(237, 243, 240);
        private static readonly Color ColPlat2 = Color.FromRgb(154, 169, 162);
        private static readonly Color ColPlat3 = Color.FromRgb(91, 105, 99);
        private static readonly Color ColWarn = Color.FromRgb(245, 176, 20);
        private static readonly Color ColErr = Color.FromRgb(248, 113, 113);
        private static readonly Color ColInfo = Color.FromRgb(125, 211, 252);

        private static readonly FontFamily FontUi = new FontFamily("Microsoft YaHei UI, Segoe UI Variable, Segoe UI");
        private static readonly FontFamily FontDisp = new FontFamily("Bahnschrift, Segoe UI Variable, Microsoft YaHei UI");
        private static readonly FontFamily FontMono = new FontFamily("Consolas, Cascadia Mono, Courier New");

        private static readonly string[] FilamentShortNames = new string[] {
            "01 校验", "02 RPF9", "03 TTPF", "04 G6RG", "05 视频", "06 着色器", "07 重链接", "08 PSO"
        };

        // Native Win11 DWM rounded corner & window shadow interop
        [DllImport("dwmapi.dll")]
        private static extern int DwmSetWindowAttribute(IntPtr hwnd, int attr, ref int attrValue, int attrSize);

        private const int DWMWA_WINDOW_CORNER_PREFERENCE = 33;
        private const int DWMWCP_ROUND = 2;

        // Direction H visual tree fields
        private Grid _rootGrid;
        private Grid _eclipseLayer;
        private BlurEffect _eclipseBlur;
        private ScaleTransform _eclipseScale;
        private Ellipse _coronaOuter;
        private ScaleTransform _coronaScale;
        private Ellipse _rimEllipse;
        private RotateTransform _rimRotate;
        private System.Windows.Shapes.Path _eclipseProgArc;
        private Ellipse _eclipseFullRing;

        // Ambient animation controller
        private Storyboard _sbAmbientBreath;
        private Storyboard _sbAmbientSpin;
        private bool _ambientStarted;
        private bool _ambientPaused;
        private bool _isWindowActive = true;
        private bool _isGameRunning;
        private bool _uiAnimationsAllowed = true;
        private bool _isClosingOrClosed;

        // Top bar & segmented nav
        private LauncherTab _currentTab = LauncherTab.Home;
        private Button _btnNavHome;
        private Button _btnNavConfig;
        private Button _btnNavLog;
        private Ellipse _navHomeDot;
        private Button _btnTopUpdatePill;
        private Button _btnHelpInfo;

        // Views & overlays
        private Grid _viewHome;
        private Grid _viewConfig;
        private Grid _viewLog;
        private Grid _helpModalOverlay;
        private Border _helpModalCard;
        private ScaleTransform _helpModalScale;

        // Home stage monument elements
        private TextBlock _lblHomeEyebrow;
        private FrameworkElement _titleHeroLarge;
        private FrameworkElement _titleHeroCompact;
        private TextBlock _lblHomeSubtitle;
        private StackPanel _pnlConvertingReadout;
        private TextBlock _lblConvertingPct;
        private TextBlock _lblStepStatus;
        private Border _telemetryStrip;
        private Ellipse _telemetryDot;
        private TextBlock _lblTelGpu;
        private TextBlock _lblTelCpu;
        private TextBlock _lblTelRam;
        private TextBlock _lblTelDisk;
        private TextBlock _lblTelRes;
        private TextBlock _lblTelKbm;
        private Border _pnlInlineLog;
        private TextBlock _lblInlineLog1;
        private TextBlock _lblInlineLog2;
        private TextBlock _lblInlineLog3;
        private Border _pnlHomeError;
        private TextBlock _lblHomeError;
        private TextBlock _lblDockMeta;

        // 8-step hairline filaments & timing
        private readonly ColumnDefinition[] _filFillCols = new ColumnDefinition[TotalSteps + 1];
        private readonly ColumnDefinition[] _filRestCols = new ColumnDefinition[TotalSteps + 1];
        private readonly TextBlock[] _filNames = new TextBlock[TotalSteps + 1];
        private readonly TextBlock[] _filTags = new TextBlock[TotalSteps + 1];
        private TextBlock _lblTiming;

        // Primary & action buttons
        private Button _btnConvert;
        private Button _btnPlay;
        private Button _btnExportLogs;
        private Button _btnToggleLog;

        // Config & Hardware page controls (100% parity with original Program.cs)
        private TextBox _txtSource;
        private Button _btnBrowse;
        private TextBlock _lblSourceStatus;
        private TextBox _txtOutput;
        private Button _btnBrowseOutput;
        private TextBlock _lblOutputStatus;
        private TextBlock _lblOutputDriveBadge;
        private TextBlock _lblHwSummaryBadge;
        private TextBlock _lblGpuTitle;
        private TextBlock _lblGpuInfo;
        private TextBlock _lblGpuBadge;
        private TextBlock _lblCpuTitle;
        private TextBlock _lblCpuInfo;
        private TextBlock _lblCpuBadge;
        private TextBlock _lblRamTitle;
        private TextBlock _lblRamInfo;
        private TextBlock _lblRamBadge;
        private TextBlock _lblDiskTitle;
        private TextBlock _lblDiskInfo;
        private TextBlock _lblDiskBadge;

        private ComboBox _cmbDisplayMode;
        private Border _pnlCustomResWrap;
        private TextBox _txtCustomRes;
        private Button _btnApplyCustomRes;
        private TextBlock _lblDisplayHint;
        private TextBlock _lblDisplayModeBadge;
        private Slider _sldMouseSens;
        private TextBox _txtMouseSens;
        private CheckBox _chkInvertY;
        private CheckBox _chkAutoUpdate;
        private Button _btnCheckUpdate;
        private Button _btnApplyUpdate;
        private TextBlock _lblUpdateStatus;
        private Border _pnlConfigError;
        private TextBlock _lblError;
        private Button _btnConfigBack;

        // Log page controls
        private TextBlock _lblLogPathHeader;
        private TextBox _txtLog;
        private Button _btnLogFoldToggle;
        private Button _btnLogExport;
        private TextBlock _lblLogFooterStatus;
        private bool _logCompactTail;

        // Semantic state cache for telemetry strip & tests
        private bool _hasActiveError;
        private string _activeErrorText = "";
        private UiSemanticTone _gpuTone = UiSemanticTone.Neutral;
        private UiSemanticTone _cpuTone = UiSemanticTone.Neutral;
        private UiSemanticTone _ramTone = UiSemanticTone.Neutral;
        private UiSemanticTone _diskTone = UiSemanticTone.Neutral;
        private double _currentProgressPermille;
        private bool _isConvertingVisualMode;
        private bool _hasStagedUpdateVisual;
        private string _stagedVersionVisual = "";

        // Internal inspection properties for unit tests
        internal LauncherTab CurrentTab { get { return _currentTab; } }
        internal bool IsHelpModalOpen { get { return _helpModalOverlay != null && _helpModalOverlay.Visibility == Visibility.Visible; } }
        internal bool HasActiveError { get { return _hasActiveError; } }
        internal string CurrentErrorText { get { return _activeErrorText ?? ""; } }
        internal bool IsAmbientAnimationRunning { get { return _ambientStarted && !_ambientPaused; } }
        internal bool IsGameRunningState { get { return _isGameRunning; } }
        internal bool IsInlineLogVisible { get { return _pnlInlineLog != null && _pnlInlineLog.Visibility == Visibility.Visible; } }
        internal bool IsCustomResInputVisible { get { return _pnlCustomResWrap != null && _pnlCustomResWrap.Visibility == Visibility.Visible; } }
        internal bool IsApplyUpdateVisible { get { return _btnApplyUpdate != null && _btnApplyUpdate.Visibility == Visibility.Visible; } }
        internal bool IsTopUpdatePillVisible { get { return _btnTopUpdatePill != null && _btnTopUpdatePill.Visibility == Visibility.Visible; } }
        internal string StepStatusText { get { return _lblStepStatus != null ? _lblStepStatus.Text : ""; } }
        internal string TimingText { get { return _lblTiming != null ? _lblTiming.Text : ""; } }
        internal string ConvertButtonText { get { return _btnConvert != null ? Convert.ToString(_btnConvert.Content) : ""; } }
        internal string PlayButtonText { get { return _btnPlay != null ? Convert.ToString(_btnPlay.Content) : ""; } }
        internal string DisplayHintText { get { return _lblDisplayHint != null ? _lblDisplayHint.Text : ""; } }
        internal string UpdateStatusText { get { return _lblUpdateStatus != null ? _lblUpdateStatus.Text : ""; } }
        internal string SourcePathText { get { return _txtSource != null ? _txtSource.Text : ""; } set { if (_txtSource != null) _txtSource.Text = value ?? ""; } }
        internal string OutputPathText { get { return _txtOutput != null ? _txtOutput.Text : ""; } set { if (_txtOutput != null) _txtOutput.Text = value ?? ""; } }
        internal string GpuInfoText { get { return _lblGpuInfo != null ? _lblGpuInfo.Text : ""; } }
        internal string CpuInfoText { get { return _lblCpuInfo != null ? _lblCpuInfo.Text : ""; } }
        internal string RamInfoText { get { return _lblRamInfo != null ? _lblRamInfo.Text : ""; } }
        internal string DiskInfoText { get { return _lblDiskInfo != null ? _lblDiskInfo.Text : ""; } }
        internal string LogText { get { return _txtLog != null ? _txtLog.Text : ""; } }
        internal int DisplayModeComboCount { get { return _cmbDisplayMode != null ? _cmbDisplayMode.Items.Count : 0; } }
        internal double MouseSensValue { get { return _mouseSensDegPerCount; } }
        internal bool MouseInvertYValue { get { return _mouseInvertY; } }
        internal bool AutoUpdateValue { get { return _autoUpdateEnabled; } }
        internal double CurrentProgressPermille { get { return _currentProgressPermille; } }

        internal static bool ShouldRunAmbientAnimationStatic(bool isWindowActive, bool isMinimized, bool isGameRunning, bool uiAnimationsAllowed) {
            return isWindowActive && !isMinimized && !isGameRunning && uiAnimationsAllowed;
        }

        private static SolidColorBrush FreezeBrush(Color c) {
            var b = new SolidColorBrush(c);
            b.Freeze();
            return b;
        }

        private static Color ToneToColor(UiSemanticTone tone) {
            switch (tone) {
                case UiSemanticTone.Success: return ColEmeraldBright;
                case UiSemanticTone.Info: return ColInfo;
                case UiSemanticTone.Warning: return ColWarn;
                case UiSemanticTone.Error: return ColErr;
                default: return ColPlat2;
            }
        }

        private void InitializeUi() {
            this.Title = string.Format("doomsday — 安装与启动器 ({0})", _version);
            this.Width = WindowLogicalWidth;
            this.Height = WindowLogicalHeight;
            this.MinWidth = WindowLogicalWidth;
            this.MaxWidth = WindowLogicalWidth;
            this.MinHeight = WindowLogicalHeight;
            this.MaxHeight = WindowLogicalHeight;
            this.WindowStyle = WindowStyle.None;
            this.ResizeMode = ResizeMode.NoResize;
            this.WindowStartupLocation = WindowStartupLocation.CenterScreen;
            this.Background = FreezeBrush(ColVoid);
            this.Foreground = FreezeBrush(ColPlat1);
            this.FontFamily = FontUi;
            this.FontSize = 12.5;
            this.SnapsToDevicePixels = true;
            this.UseLayoutRounding = true;
            TextOptions.SetTextFormattingMode(this, TextFormattingMode.Display);
            TextOptions.SetTextRenderingMode(this, TextRenderingMode.ClearType);

            try {
                _uiAnimationsAllowed = SystemParameters.ClientAreaAnimation;
            } catch {
                _uiAnimationsAllowed = true;
            }

            _rootGrid = new Grid {
                Width = WindowLogicalWidth,
                Height = WindowLogicalHeight,
                Background = FreezeBrush(ColVoid),
                ClipToBounds = true
            };

            // Layer 0: Monumental Doomsday Emerald Eclipse backdrop
            _eclipseLayer = BuildEclipseLayer();
            _rootGrid.Children.Add(_eclipseLayer);

            // Outer chrome container (top bar + view host)
            var chromeDock = new DockPanel { LastChildFill = true };

            // Layer 1: Minimal Floating Header with 3-Segment Frosted Nav
            Grid topBar = BuildTopBar();
            DockPanel.SetDock(topBar, Dock.Top);
            chromeDock.Children.Add(topBar);

            // Layer 2: Fixed-size View Host (Home / Config / Log)
            var viewHost = new Grid { ClipToBounds = true };
            _viewHome = BuildHomeView();
            _viewConfig = BuildConfigView();
            _viewLog = BuildLogView();

            _viewConfig.Visibility = Visibility.Collapsed;
            _viewConfig.Opacity = 0.0;
            _viewLog.Visibility = Visibility.Collapsed;
            _viewLog.Opacity = 0.0;

            viewHost.Children.Add(_viewHome);
            viewHost.Children.Add(_viewConfig);
            viewHost.Children.Add(_viewLog);
            chromeDock.Children.Add(viewHost);
            _rootGrid.Children.Add(chromeDock);

            // Layer 3: Frosted Modal Overlay (操作表与配置要求)
            _helpModalOverlay = BuildHelpModalOverlay();
            _rootGrid.Children.Add(_helpModalOverlay);

            // Subtle 1px outer obsidian platinum frame
            var outerFrame = new Border {
                BorderBrush = FreezeBrush(Color.FromArgb(42, 210, 240, 228)),
                BorderThickness = new Thickness(1),
                IsHitTestVisible = false
            };
            _rootGrid.Children.Add(outerFrame);

            this.Content = _rootGrid;

            // Keyboard shortcut: Esc closes help modal or returns to Home
            this.PreviewKeyDown += delegate(object s, KeyEventArgs ke) {
                if (ke.Key == Key.Escape) {
                    if (IsHelpModalOpen) {
                        SetHelpModalVisible(false, true);
                        ke.Handled = true;
                    } else if (_currentTab != LauncherTab.Home) {
                        SwitchTab(LauncherTab.Home, true);
                        ke.Handled = true;
                    }
                }
            };

            // Win11 native rounded corners + shadow on window handle creation
            this.SourceInitialized += delegate {
                try {
                    IntPtr hwnd = new WindowInteropHelper(this).Handle;
                    if (hwnd != IntPtr.Zero) {
                        int pref = DWMWCP_ROUND;
                        DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, ref pref, sizeof(int));
                    }
                } catch { }
            };

            // Ambient animation pause/resume on focus/minimize changes
            this.Activated += delegate {
                _isWindowActive = true;
                UpdateAmbientAnimationState();
            };
            this.Deactivated += delegate {
                _isWindowActive = false;
                UpdateAmbientAnimationState();
            };
            this.StateChanged += delegate {
                UpdateAmbientAnimationState();
            };

            BuildAmbientStoryboards();
            UpdateStepFilamentsUi(new double[TotalSteps + 1], null);
        }

        // =========================================================================
        // Layer 0: Monumental Doomsday Emerald Eclipse
        // =========================================================================
        private Grid BuildEclipseLayer() {
            var layer = new Grid {
                Width = WindowLogicalWidth,
                Height = WindowLogicalHeight,
                IsHitTestVisible = false,
                RenderTransformOrigin = new Point(0.5, 0.44)
            };
            _eclipseScale = new ScaleTransform(1.0, 1.0);
            layer.RenderTransform = _eclipseScale;
            _eclipseBlur = new BlurEffect { Radius = 0.0, RenderingBias = RenderingBias.Performance };
            layer.Effect = _eclipseBlur;

            // Deep abyssal background with centered emerald corona radial wash
            var coronaBg = new RadialGradientBrush {
                GradientOrigin = new Point(0.5, 0.435),
                Center = new Point(0.5, 0.435),
                RadiusX = 0.48,
                RadiusY = 0.56
            };
            coronaBg.GradientStops.Add(new GradientStop(Color.FromRgb(11, 38, 28), 0.0));
            coronaBg.GradientStops.Add(new GradientStop(Color.FromRgb(7, 24, 18), 0.34));
            coronaBg.GradientStops.Add(new GradientStop(Color.FromRgb(5, 10, 8), 0.58));
            coronaBg.GradientStops.Add(new GradientStop(Color.FromRgb(2, 4, 3), 1.0));
            coronaBg.Freeze();
            layer.Children.Add(new Rectangle { Fill = coronaBg });

            // Atmospheric emerald aura ring gradient
            var auraGrad = new RadialGradientBrush {
                GradientOrigin = new Point(0.5, 0.435),
                Center = new Point(0.5, 0.435),
                RadiusX = 0.32,
                RadiusY = 0.42
            };
            auraGrad.GradientStops.Add(new GradientStop(Color.FromArgb(0, 0, 0, 0), 0.0));
            auraGrad.GradientStops.Add(new GradientStop(Color.FromArgb(148, 13, 89, 61), 0.42));
            auraGrad.GradientStops.Add(new GradientStop(Color.FromArgb(84, 44, 230, 155), 0.54));
            auraGrad.GradientStops.Add(new GradientStop(Color.FromArgb(46, 8, 54, 36), 0.68));
            auraGrad.GradientStops.Add(new GradientStop(Color.FromArgb(0, 2, 4, 3), 1.0));
            auraGrad.Freeze();
            layer.Children.Add(new Rectangle { Fill = auraGrad });

            // Canvas for exact 960x580 architectural geometry centered at (480, 252)
            var canvas = new Canvas { Width = WindowLogicalWidth, Height = WindowLogicalHeight };

            // Architectural subtle axis hairlines
            var axisBrush = FreezeBrush(Color.FromArgb(12, 184, 245, 220));
            canvas.Children.Add(new Line { X1 = 480, Y1 = 0, X2 = 480, Y2 = 580, Stroke = axisBrush, StrokeThickness = 1 });
            canvas.Children.Add(new Line { X1 = 0, Y1 = 252, X2 = 960, Y2 = 252, Stroke = axisBrush, StrokeThickness = 1 });

            // Horizon light bleed beneath eclipse
            var bleed = new Ellipse {
                Width = 680,
                Height = 52,
                Fill = FreezeBrush(Color.FromArgb(20, 44, 230, 155)),
                Effect = new BlurEffect { Radius = 30, RenderingBias = RenderingBias.Performance }
            };
            Canvas.SetLeft(bleed, 480 - 340);
            Canvas.SetTop(bleed, 252 - 26);
            canvas.Children.Add(bleed);

            // Outer breathing soft corona halo
            _coronaScale = new ScaleTransform(1.0, 1.0);
            _coronaOuter = new Ellipse {
                Width = 288,
                Height = 288,
                Stroke = FreezeBrush(Color.FromRgb(30, 215, 138)),
                StrokeThickness = 18,
                Opacity = 0.25,
                RenderTransformOrigin = new Point(0.5, 0.5),
                RenderTransform = _coronaScale,
                Effect = new BlurEffect { Radius = 28, RenderingBias = RenderingBias.Performance }
            };
            Canvas.SetLeft(_coronaOuter, 480 - 144);
            Canvas.SetTop(_coronaOuter, 252 - 144);
            canvas.Children.Add(_coronaOuter);

            // Fine inner glow ring
            var fineGlow = new Ellipse {
                Width = 284,
                Height = 284,
                Stroke = FreezeBrush(ColEmeraldBright),
                StrokeThickness = 3.2,
                Opacity = 0.56,
                Effect = new BlurEffect { Radius = 8, RenderingBias = RenderingBias.Performance }
            };
            Canvas.SetLeft(fineGlow, 480 - 142);
            Canvas.SetTop(fineGlow, 252 - 142);
            canvas.Children.Add(fineGlow);

            // Pitch-black obsidian eclipse inner disc
            var disc = new Ellipse {
                Width = 278,
                Height = 278,
                Fill = FreezeBrush(ColEclipseDisc)
            };
            Canvas.SetLeft(disc, 480 - 139);
            Canvas.SetTop(disc, 252 - 139);
            canvas.Children.Add(disc);

            // Razor-crisp rotating platinum/emerald rim
            var rimBrush = new LinearGradientBrush { StartPoint = new Point(0, 0), EndPoint = new Point(1, 1) };
            rimBrush.GradientStops.Add(new GradientStop(Color.FromArgb(238, 216, 255, 240), 0.0));
            rimBrush.GradientStops.Add(new GradientStop(Color.FromArgb(205, 44, 230, 155), 0.35));
            rimBrush.GradientStops.Add(new GradientStop(Color.FromArgb(115, 12, 74, 51), 0.72));
            rimBrush.GradientStops.Add(new GradientStop(Color.FromArgb(24, 4, 7, 6), 1.0));
            rimBrush.Freeze();
            _rimRotate = new RotateTransform(0);
            _rimEllipse = new Ellipse {
                Width = 280,
                Height = 280,
                Stroke = rimBrush,
                StrokeThickness = 1.5,
                Opacity = 0.92,
                RenderTransformOrigin = new Point(0.5, 0.5),
                RenderTransform = _rimRotate
            };
            Canvas.SetLeft(_rimEllipse, 480 - 140);
            Canvas.SetTop(_rimEllipse, 252 - 140);
            canvas.Children.Add(_rimEllipse);

            // Converting perimeter reactor progress arc (radius 146 around 480,252)
            _eclipseProgArc = new System.Windows.Shapes.Path {
                Stroke = FreezeBrush(ColEmeraldBright),
                StrokeThickness = 2.8,
                StrokeStartLineCap = PenLineCap.Round,
                StrokeEndLineCap = PenLineCap.Round,
                Opacity = 0.0,
                Effect = new DropShadowEffect {
                    Color = ColEmeraldBright,
                    BlurRadius = 14,
                    ShadowDepth = 0,
                    Opacity = 0.72
                }
            };
            canvas.Children.Add(_eclipseProgArc);

            // Closed ring used at 100% completion (avoids degenerate 360-deg ArcSegment)
            _eclipseFullRing = new Ellipse {
                Width = 292,
                Height = 292,
                Stroke = FreezeBrush(ColEmeraldBright),
                StrokeThickness = 2.6,
                Opacity = 0.0,
                Effect = new DropShadowEffect {
                    Color = ColEmeraldBright,
                    BlurRadius = 14,
                    ShadowDepth = 0,
                    Opacity = 0.65
                }
            };
            Canvas.SetLeft(_eclipseFullRing, 480 - 146);
            Canvas.SetTop(_eclipseFullRing, 252 - 146);
            canvas.Children.Add(_eclipseFullRing);

            layer.Children.Add(canvas);
            return layer;
        }

        private void UpdateEclipseProgressArc(double permille, bool showRing) {
            if (_eclipseProgArc == null || _eclipseFullRing == null) return;
            double frac = Math.Max(0.0, Math.Min(1.0, permille / 1000.0));
            if (!showRing || frac <= 0.001) {
                _eclipseProgArc.Data = null;
                _eclipseProgArc.Opacity = 0.0;
                _eclipseFullRing.Opacity = 0.0;
                return;
            }
            if (frac >= 0.998) {
                _eclipseProgArc.Data = null;
                _eclipseProgArc.Opacity = 0.0;
                _eclipseFullRing.Opacity = 0.88;
                return;
            }
            _eclipseFullRing.Opacity = 0.0;
            const double cx = 480.0;
            const double cy = 252.0;
            const double r = 146.0;
            double angleRad = (frac * 360.0 - 90.0) * Math.PI / 180.0;
            Point startPt = new Point(cx, cy - r);
            Point endPt = new Point(cx + r * Math.Cos(angleRad), cy + r * Math.Sin(angleRad));
            bool isLarge = frac > 0.5;
            var fig = new PathFigure { StartPoint = startPt, IsClosed = false };
            fig.Segments.Add(new ArcSegment(endPt, new Size(r, r), 0, isLarge, SweepDirection.Clockwise, true));
            var geo = new PathGeometry();
            geo.Figures.Add(fig);
            geo.Freeze();
            _eclipseProgArc.Data = geo;
            _eclipseProgArc.Opacity = 0.95;
        }

        // =========================================================================
        // Layer 1: Minimal Top Bar + Floating 3-Segment Frosted Capsule
        // =========================================================================
        private Grid BuildTopBar() {
            var bar = new Grid {
                Height = 54,
                Background = Brushes.Transparent
            };
            bar.MouseLeftButtonDown += delegate(object s, MouseButtonEventArgs e) {
                if (e.ButtonState == MouseButtonState.Pressed) {
                    try { this.DragMove(); } catch { }
                }
            };

            // Left: Forged Titanium D Seal + Title
            var leftStack = new StackPanel {
                Orientation = Orientation.Horizontal,
                VerticalAlignment = VerticalAlignment.Center,
                HorizontalAlignment = HorizontalAlignment.Left,
                Margin = new Thickness(22, 0, 0, 0)
            };

            var sealBorder = new Border {
                Width = 24,
                Height = 24,
                CornerRadius = new CornerRadius(7),
                BorderBrush = FreezeBrush(Color.FromArgb(72, 184, 245, 220)),
                BorderThickness = new Thickness(1),
                Margin = new Thickness(0, 0, 10, 0),
                Background = CreateLinearBrush(Color.FromRgb(37, 51, 45), Color.FromRgb(10, 17, 14), 145)
            };
            sealBorder.Child = new TextBlock {
                Text = "D",
                FontFamily = FontDisp,
                FontSize = 13,
                FontWeight = FontWeights.Bold,
                Foreground = FreezeBrush(Color.FromRgb(221, 245, 235)),
                HorizontalAlignment = HorizontalAlignment.Center,
                VerticalAlignment = VerticalAlignment.Center
            };

            var lblWinTitle = new TextBlock {
                Text = string.Format("doomsday — 安装与启动器 ({0})", _version),
                FontSize = 12,
                FontWeight = FontWeights.SemiBold,
                Foreground = FreezeBrush(Color.FromArgb(220, 237, 243, 240)),
                VerticalAlignment = VerticalAlignment.Center
            };
            leftStack.Children.Add(sealBorder);
            leftStack.Children.Add(lblWinTitle);
            bar.Children.Add(leftStack);

            // Center: Floating iOS Frosted 3-Segment Nav Capsule
            var segOuter = new Border {
                Height = 32,
                CornerRadius = new CornerRadius(16),
                Padding = new Thickness(3),
                HorizontalAlignment = HorizontalAlignment.Center,
                VerticalAlignment = VerticalAlignment.Center,
                Background = FreezeBrush(Color.FromArgb(190, 6, 10, 8)),
                BorderBrush = FreezeBrush(Color.FromArgb(42, 210, 240, 228)),
                BorderThickness = new Thickness(1)
            };
            var segPanel = new StackPanel { Orientation = Orientation.Horizontal };

            _navHomeDot = new Ellipse {
                Width = 5,
                Height = 5,
                Fill = FreezeBrush(ColEmeraldBright),
                Margin = new Thickness(0, 0, 6, 0),
                VerticalAlignment = VerticalAlignment.Center
            };
            var homeContent = new StackPanel { Orientation = Orientation.Horizontal, VerticalAlignment = VerticalAlignment.Center };
            homeContent.Children.Add(_navHomeDot);
            homeContent.Children.Add(new TextBlock { Text = "启动", VerticalAlignment = VerticalAlignment.Center });

            _btnNavHome = CreateSegButton(homeContent, true);
            _btnNavHome.Click += delegate { SwitchTab(LauncherTab.Home, true); };

            _btnNavConfig = CreateSegButton(new TextBlock { Text = "配置与硬件", VerticalAlignment = VerticalAlignment.Center }, false);
            _btnNavConfig.Margin = new Thickness(2, 0, 0, 0);
            _btnNavConfig.Click += delegate { SwitchTab(LauncherTab.Config, true); };

            _btnNavLog = CreateSegButton(new TextBlock { Text = "日志", VerticalAlignment = VerticalAlignment.Center }, false);
            _btnNavLog.Margin = new Thickness(2, 0, 0, 0);
            _btnNavLog.Click += delegate { SwitchTab(LauncherTab.Log, true); };

            segPanel.Children.Add(_btnNavHome);
            segPanel.Children.Add(_btnNavConfig);
            segPanel.Children.Add(_btnNavLog);
            segOuter.Child = segPanel;
            bar.Children.Add(segOuter);

            // Right: Update Status Pill + Help Pill + Min/Close Circular Buttons
            var rightStack = new StackPanel {
                Orientation = Orientation.Horizontal,
                VerticalAlignment = VerticalAlignment.Center,
                HorizontalAlignment = HorizontalAlignment.Right,
                Margin = new Thickness(0, 0, 18, 0)
            };

            _btnTopUpdatePill = CreateGhostPillButton("已是最新", 28, 11);
            _btnTopUpdatePill.Margin = new Thickness(0, 0, 7, 0);
            _btnTopUpdatePill.Click += delegate {
                if (_hasStagedUpdateVisual) {
                    ApplyStagedUpdateAndRestart(true);
                } else {
                    StartUpdateCheck(true, false);
                }
            };

            _btnHelpInfo = CreateGhostPillButton("操作表", 28, 11);
            _btnHelpInfo.Margin = new Thickness(0, 0, 8, 0);
            _btnHelpInfo.Click += delegate { SetHelpModalVisible(true, true); };

            var btnMin = CreateCircularWinButton("—", false);
            btnMin.ToolTip = "最小化";
            btnMin.Margin = new Thickness(0, 0, 6, 0);
            btnMin.Click += delegate { this.WindowState = WindowState.Minimized; };

            var btnClose = CreateCircularWinButton("✕", true);
            btnClose.ToolTip = "关闭";
            btnClose.Click += delegate { this.Close(); };

            rightStack.Children.Add(_btnTopUpdatePill);
            rightStack.Children.Add(_btnHelpInfo);
            rightStack.Children.Add(btnMin);
            rightStack.Children.Add(btnClose);
            bar.Children.Add(rightStack);

            return bar;
        }

        // =========================================================================
        // Layer 2A: Home Monument Stage (Zero Bloat)
        // =========================================================================
        private Grid BuildHomeView() {
            var root = new Grid {
                Margin = new Thickness(26, 0, 26, 20)
            };
            root.RowDefinitions.Add(new RowDefinition { Height = new GridLength(1, GridUnitType.Star) });
            root.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto }); // Alert / Telemetry / Inline Log
            root.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto }); // Bottom Action Dock

            // Row 0: Center Monument over Eclipse
            var monument = new StackPanel {
                HorizontalAlignment = HorizontalAlignment.Center,
                VerticalAlignment = VerticalAlignment.Center,
                Margin = new Thickness(0, 0, 0, 6)
            };

            _lblHomeEyebrow = new TextBlock {
                Text = "LOCAL NATIVE BUILD · CHECKING HARDWARE",
                FontFamily = FontMono,
                FontSize = 10.5,
                Foreground = FreezeBrush(Color.FromArgb(190, 184, 245, 220)),
                HorizontalAlignment = HorizontalAlignment.Center,
                Margin = new Thickness(0, 0, 0, 8)
            };

            _titleHeroLarge = CreateTrackedTitaniumWordmark("doomsday", 58, 10.5);
            _titleHeroCompact = CreateTrackedTitaniumWordmark("doomsday", 26, 6.5);
            _titleHeroCompact.Opacity = 0.78;
            _titleHeroCompact.Visibility = Visibility.Collapsed;

            _pnlConvertingReadout = new StackPanel {
                HorizontalAlignment = HorizontalAlignment.Center,
                Visibility = Visibility.Collapsed,
                Margin = new Thickness(0, 4, 0, 0)
            };
            _lblConvertingPct = new TextBlock {
                Text = "0.0%",
                FontFamily = FontDisp,
                FontSize = 44,
                FontWeight = FontWeights.Light,
                Foreground = FreezeBrush(Colors.White),
                HorizontalAlignment = HorizontalAlignment.Center,
                Effect = new DropShadowEffect { Color = ColEmeraldBright, BlurRadius = 26, ShadowDepth = 0, Opacity = 0.35 }
            };
            _lblStepStatus = new TextBlock {
                Text = "就绪：请选择 1.0.2.1 游戏本体位置后点击“转译”",
                FontSize = 12,
                Foreground = FreezeBrush(ColEmeraldPale),
                HorizontalAlignment = HorizontalAlignment.Center,
                TextAlignment = TextAlignment.Center,
                TextTrimming = TextTrimming.CharacterEllipsis,
                MaxWidth = 680,
                Margin = new Thickness(0, 4, 0, 0)
            };
            _pnlConvertingReadout.Children.Add(_lblConvertingPct);
            _pnlConvertingReadout.Children.Add(_lblStepStatus);

            _lblHomeSubtitle = new TextBlock {
                Text = "原生本地转译 · 免手柄键鼠与 Xbox 手柄无缝共存",
                FontSize = 12.5,
                Foreground = FreezeBrush(ColPlat2),
                HorizontalAlignment = HorizontalAlignment.Center,
                Margin = new Thickness(0, 10, 0, 0)
            };

            monument.Children.Add(_lblHomeEyebrow);
            monument.Children.Add(_titleHeroLarge);
            monument.Children.Add(_titleHeroCompact);
            monument.Children.Add(_pnlConvertingReadout);
            monument.Children.Add(_lblHomeSubtitle);
            Grid.SetRow(monument, 0);
            root.Children.Add(monument);

            // Row 1: Slot holding Error Banner / Telemetry Strip / Inline 3-Line Log
            var midSlot = new StackPanel {
                HorizontalAlignment = HorizontalAlignment.Stretch,
                Margin = new Thickness(0, 0, 0, 11)
            };

            // Alert / Error Banner on Home Stage (collapsed unless error)
            _pnlHomeError = new Border {
                Visibility = Visibility.Collapsed,
                CornerRadius = new CornerRadius(12),
                Padding = new Thickness(14, 8, 12, 8),
                Margin = new Thickness(0, 0, 0, 8),
                Background = FreezeBrush(Color.FromArgb(208, 56, 13, 19)),
                BorderBrush = FreezeBrush(Color.FromArgb(140, 248, 113, 113)),
                BorderThickness = new Thickness(1)
            };
            var errGrid = new DockPanel { LastChildFill = true };
            var btnErrFix = CreateGhostPillButton("前往配置", 24, 10.5);
            btnErrFix.Margin = new Thickness(10, 0, 0, 0);
            btnErrFix.Click += delegate { SwitchTab(LauncherTab.Config, true); };
            DockPanel.SetDock(btnErrFix, Dock.Right);
            errGrid.Children.Add(btnErrFix);

            _lblHomeError = new TextBlock {
                Foreground = FreezeBrush(Color.FromRgb(254, 215, 215)),
                FontSize = 11.5,
                TextWrapping = TextWrapping.Wrap,
                VerticalAlignment = VerticalAlignment.Center
            };
            errGrid.Children.Add(_lblHomeError);
            _pnlHomeError.Child = errGrid;
            midSlot.Children.Add(_pnlHomeError);

            // Single-line Telemetry Summary Pill (clickable -> Config page)
            _telemetryStrip = new Border {
                HorizontalAlignment = HorizontalAlignment.Center,
                CornerRadius = new CornerRadius(99),
                Padding = new Thickness(16, 7, 16, 7),
                Background = FreezeBrush(Color.FromArgb(156, 8, 13, 11)),
                BorderBrush = FreezeBrush(Color.FromArgb(36, 210, 240, 228)),
                BorderThickness = new Thickness(1),
                Cursor = Cursors.Hand,
                ToolTip = "点击进入“配置与硬件”查看与修改详情"
            };
            _telemetryStrip.MouseLeftButtonUp += delegate { SwitchTab(LauncherTab.Config, true); };
            var telRow = new StackPanel { Orientation = Orientation.Horizontal, VerticalAlignment = VerticalAlignment.Center };
            _telemetryDot = new Ellipse {
                Width = 6,
                Height = 6,
                Fill = FreezeBrush(ColEmeraldBright),
                Margin = new Thickness(0, 0, 7, 0),
                VerticalAlignment = VerticalAlignment.Center
            };
            _lblTelGpu = CreateTelText("显卡检测中…");
            _lblTelCpu = CreateTelText("CPU 检测中…");
            _lblTelRam = CreateTelText("内存检测中…");
            _lblTelDisk = CreateTelText("磁盘检测中…");
            _lblTelRes = CreateTelText("自动全屏");
            _lblTelKbm = CreateTelText("键鼠 0.07°");

            telRow.Children.Add(_telemetryDot);
            telRow.Children.Add(_lblTelGpu);
            telRow.Children.Add(CreateTelDivider());
            telRow.Children.Add(_lblTelCpu);
            telRow.Children.Add(CreateTelDivider());
            telRow.Children.Add(_lblTelRam);
            telRow.Children.Add(CreateTelDivider());
            telRow.Children.Add(_lblTelDisk);
            telRow.Children.Add(CreateTelDivider());
            telRow.Children.Add(_lblTelRes);
            telRow.Children.Add(CreateTelDivider());
            telRow.Children.Add(_lblTelKbm);
            _telemetryStrip.Child = telRow;
            midSlot.Children.Add(_telemetryStrip);

            // Inline 3-Line Translucent Live Log (shown during conversion)
            _pnlInlineLog = new Border {
                Visibility = Visibility.Collapsed,
                CornerRadius = new CornerRadius(14),
                Padding = new Thickness(14, 8, 14, 8),
                Background = FreezeBrush(Color.FromArgb(196, 4, 7, 6)),
                BorderBrush = FreezeBrush(Color.FromArgb(34, 210, 240, 228)),
                BorderThickness = new Thickness(1)
            };
            var ilStack = new StackPanel();
            _lblInlineLog1 = CreateInlineLogLine();
            _lblInlineLog2 = CreateInlineLogLine();
            _lblInlineLog3 = CreateInlineLogLine();
            ilStack.Children.Add(_lblInlineLog1);
            ilStack.Children.Add(_lblInlineLog2);
            ilStack.Children.Add(_lblInlineLog3);
            _pnlInlineLog.Child = ilStack;
            midSlot.Children.Add(_pnlInlineLog);

            Grid.SetRow(midSlot, 1);
            root.Children.Add(midSlot);

            // Row 2: Floating Bottom Smoked Obsidian Action Dock
            var dock = CreateObsidianGlassCard(20, new Thickness(18, 13, 18, 13));
            var dockStack = new StackPanel();

            // Top sub-row: 8-Segment Hairline Filaments + Right Clock
            var filDock = new DockPanel { LastChildFill = true, Margin = new Thickness(0, 0, 0, 11) };
            _lblTiming = new TextBlock {
                Text = "已用 --:-- · 剩余 --:--",
                FontFamily = FontMono,
                FontSize = 11,
                Foreground = FreezeBrush(ColPlat2),
                VerticalAlignment = VerticalAlignment.Center,
                Margin = new Thickness(14, 0, 0, 0)
            };
            DockPanel.SetDock(_lblTiming, Dock.Right);
            filDock.Children.Add(_lblTiming);

            var filGrid = new UniformGrid { Columns = TotalSteps, Rows = 1 };
            for (int s = 1; s <= TotalSteps; s++) {
                var cell = new StackPanel { Margin = new Thickness(s == 1 ? 0 : 3, 0, s == TotalSteps ? 0 : 3, 0) };
                var track = new Border {
                    Height = 3.5,
                    CornerRadius = new CornerRadius(2),
                    Background = FreezeBrush(Color.FromArgb(30, 210, 240, 228)),
                    ClipToBounds = true,
                    Margin = new Thickness(0, 0, 0, 4)
                };
                var fillGrid = new Grid();
                var cFill = new ColumnDefinition { Width = new GridLength(0.0, GridUnitType.Star) };
                var cRest = new ColumnDefinition { Width = new GridLength(1.0, GridUnitType.Star) };
                fillGrid.ColumnDefinitions.Add(cFill);
                fillGrid.ColumnDefinitions.Add(cRest);
                var fill = new Border {
                    Height = 3.5,
                    CornerRadius = new CornerRadius(2),
                    Background = CreateLinearBrush(ColEmeraldMid, ColEmeraldBright, 0)
                };
                Grid.SetColumn(fill, 0);
                fillGrid.Children.Add(fill);
                track.Child = fillGrid;
                _filFillCols[s] = cFill;
                _filRestCols[s] = cRest;

                var lblRow = new DockPanel { LastChildFill = true };
                var tag = new TextBlock {
                    Text = "",
                    FontFamily = FontMono,
                    FontSize = 9.5,
                    Foreground = FreezeBrush(ColPlat3),
                    VerticalAlignment = VerticalAlignment.Center
                };
                DockPanel.SetDock(tag, Dock.Right);
                lblRow.Children.Add(tag);
                var name = new TextBlock {
                    Text = FilamentShortNames[s - 1],
                    FontSize = 10,
                    Foreground = FreezeBrush(ColPlat3),
                    TextTrimming = TextTrimming.CharacterEllipsis
                };
                lblRow.Children.Add(name);
                _filTags[s] = tag;
                _filNames[s] = name;

                cell.Children.Add(track);
                cell.Children.Add(lblRow);
                filGrid.Children.Add(cell);
            }
            filDock.Children.Add(filGrid);
            dockStack.Children.Add(filDock);

            // Bottom sub-row: Utility pills left, Forged CTA pair right
            var actDock = new DockPanel { LastChildFill = true };

            var rightActs = new StackPanel { Orientation = Orientation.Horizontal, VerticalAlignment = VerticalAlignment.Center };
            _btnConvert = CreatePrimaryCtaButton("开始转译", true);
            _btnConvert.Margin = new Thickness(0, 0, 9, 0);
            _btnConvert.Click += OnConvertClicked;

            _btnPlay = CreateSecondaryCtaButton("开始游戏");
            _btnPlay.IsEnabled = false;
            _btnPlay.Click += OnPlayClicked;

            rightActs.Children.Add(_btnConvert);
            rightActs.Children.Add(_btnPlay);
            DockPanel.SetDock(rightActs, Dock.Right);
            actDock.Children.Add(rightActs);

            var leftActs = new StackPanel { Orientation = Orientation.Horizontal, VerticalAlignment = VerticalAlignment.Center };
            _btnExportLogs = CreateGhostPillButton("导出日志", 32, 11.5);
            _btnExportLogs.Margin = new Thickness(0, 0, 8, 0);
            _btnExportLogs.Click += OnExportLogsClicked;

            _btnToggleLog = CreateGhostPillButton("展开日志 ▼", 32, 11.5);
            _btnToggleLog.Margin = new Thickness(0, 0, 12, 0);
            _btnToggleLog.Click += OnToggleLogClicked;

            _lblDockMeta = new TextBlock {
                Text = "原件只读 · 绝不触碰 290 GB 转译目录",
                FontSize = 11.5,
                Foreground = FreezeBrush(ColPlat2),
                VerticalAlignment = VerticalAlignment.Center,
                TextTrimming = TextTrimming.CharacterEllipsis,
                MaxWidth = 310
            };

            leftActs.Children.Add(_btnExportLogs);
            leftActs.Children.Add(_btnToggleLog);
            leftActs.Children.Add(_lblDockMeta);
            actDock.Children.Add(leftActs);

            dockStack.Children.Add(actDock);
            SetGlassCardContent(dock, dockStack);

            Grid.SetRow(dock, 2);
            root.Children.Add(dock);
            return root;
        }

        // =========================================================================
        // Layer 2B: Configuration & Hardware Single-Sheet Obsidian Glass Cabin
        // =========================================================================
        private Grid BuildConfigView() {
            var wrap = new Grid { Margin = new Thickness(24, 6, 24, 18) };
            var sheet = CreateObsidianGlassCard(22, new Thickness(0));

            var cols = new Grid();
            cols.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1.16, GridUnitType.Star) });
            cols.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(0.84, GridUnitType.Star) });

            // LEFT COLUMN: Paths + Display & Native KBM + Auto-Update
            var leftDock = new DockPanel { Margin = new Thickness(24, 18, 22, 16), LastChildFill = false };

            // 01 // Paths
            var secPaths = new StackPanel();
            secPaths.Children.Add(CreateKickerText("01 // 目录配置与原件校验"));

            // Source row
            var srcHdr = new DockPanel { Margin = new Thickness(0, 0, 0, 5) };
            _lblSourceStatus = new TextBlock {
                Text = "请选择原版 1.0.2.1 游戏目录",
                FontSize = 11,
                Foreground = FreezeBrush(ColPlat2),
                TextTrimming = TextTrimming.CharacterEllipsis,
                MaxWidth = 340
            };
            DockPanel.SetDock(_lblSourceStatus, Dock.Right);
            srcHdr.Children.Add(_lblSourceStatus);
            srcHdr.Children.Add(new TextBlock { Text = "游戏本体位置", FontSize = 12, FontWeight = FontWeights.SemiBold, Foreground = FreezeBrush(ColPlat1) });
            secPaths.Children.Add(srcHdr);

            var srcRow = new DockPanel { Margin = new Thickness(0, 0, 0, 12) };
            _btnBrowse = CreateObsidianRectButton("浏览…", 33, 14);
            _btnBrowse.Margin = new Thickness(8, 0, 0, 0);
            _btnBrowse.Click += OnBrowseClicked;
            DockPanel.SetDock(_btnBrowse, Dock.Right);
            srcRow.Children.Add(_btnBrowse);
            var srcInputWrap = CreateObsidianInputContainer("只读原件", out _txtSource);
            _txtSource.TextChanged += delegate { OnSourcePathChanged(); };
            srcRow.Children.Add(srcInputWrap);
            secPaths.Children.Add(srcRow);

            // Output row
            var outHdr = new DockPanel { Margin = new Thickness(0, 0, 0, 5) };
            _lblOutputStatus = new TextBlock {
                Text = "请选择转译产物存放目录（需 ≥ 320 GB）",
                FontSize = 11,
                Foreground = FreezeBrush(ColPlat2),
                TextTrimming = TextTrimming.CharacterEllipsis,
                MaxWidth = 340
            };
            DockPanel.SetDock(_lblOutputStatus, Dock.Right);
            outHdr.Children.Add(_lblOutputStatus);
            outHdr.Children.Add(new TextBlock { Text = "游戏转译目录", FontSize = 12, FontWeight = FontWeights.SemiBold, Foreground = FreezeBrush(ColPlat1) });
            secPaths.Children.Add(outHdr);

            var outRow = new DockPanel { Margin = new Thickness(0, 0, 0, 4) };
            _btnBrowseOutput = CreateObsidianRectButton("浏览…", 33, 14);
            _btnBrowseOutput.Margin = new Thickness(8, 0, 0, 0);
            _btnBrowseOutput.Click += OnBrowseOutputClicked;
            DockPanel.SetDock(_btnBrowseOutput, Dock.Right);
            outRow.Children.Add(_btnBrowseOutput);
            var outInputWrap = CreateObsidianInputContainer("分离存放", out _txtOutput, out _lblOutputDriveBadge);
            _txtOutput.TextChanged += delegate { OnOutputPathChanged(); };
            outRow.Children.Add(outInputWrap);
            secPaths.Children.Add(outRow);

            secPaths.Children.Add(new TextBlock {
                Text = "产物约 290 GB（写入 assets\\ 与 build\\），切勿选在原件目录里",
                FontSize = 10.5,
                Foreground = FreezeBrush(ColPlat3),
                Margin = new Thickness(0, 0, 0, 12)
            });

            DockPanel.SetDock(secPaths, Dock.Top);
            leftDock.Children.Add(secPaths);

            // Hairline divider
            var hr1 = new Border { Height = 1, Background = CreateFadeHairline(), Margin = new Thickness(0, 0, 0, 13) };
            DockPanel.SetDock(hr1, Dock.Top);
            leftDock.Children.Add(hr1);

            // 02 // Display Resolution + Native KBM
            var secCtrl = new StackPanel();
            secCtrl.Children.Add(CreateKickerText("02 // 显示分辨率与原生键鼠"));

            var ctrlGrid = new Grid();
            ctrlGrid.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1.06, GridUnitType.Star) });
            ctrlGrid.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(0.94, GridUnitType.Star) });

            // Left sub-col: Display resolution
            var dispCol = new StackPanel { Margin = new Thickness(0, 0, 12, 0) };
            var dispHdr = new DockPanel { Margin = new Thickness(0, 0, 0, 6) };
            _lblDisplayModeBadge = new TextBlock { Text = "无边框全屏", FontSize = 10.5, Foreground = FreezeBrush(ColEmeraldBright) };
            DockPanel.SetDock(_lblDisplayModeBadge, Dock.Right);
            dispHdr.Children.Add(_lblDisplayModeBadge);
            dispHdr.Children.Add(new TextBlock { Text = "游戏分辨率", FontSize = 12, FontWeight = FontWeights.SemiBold, Foreground = FreezeBrush(ColPlat1) });
            dispCol.Children.Add(dispHdr);

            _cmbDisplayMode = CreateObsidianComboBox();
            _cmbDisplayMode.Items.Add("跟随桌面（自动）");
            _cmbDisplayMode.Items.Add("1280×720 (720p)");
            _cmbDisplayMode.Items.Add("1600×900 (900p)");
            _cmbDisplayMode.Items.Add("1920×1080 (1080p)");
            _cmbDisplayMode.Items.Add("2560×1440 (1440p)");
            _cmbDisplayMode.Items.Add("3840×2160 (4K)");
            _cmbDisplayMode.Items.Add("自定义…");
            _cmbDisplayMode.SelectedIndex = 0;
            _cmbDisplayMode.SelectionChanged += OnDisplayModeComboChanged;
            dispCol.Children.Add(_cmbDisplayMode);

            // Custom resolution inline input + apply button (shown when "自定义…" active)
            var customRow = new DockPanel { Margin = new Thickness(0, 6, 0, 0) };
            _btnApplyCustomRes = CreateObsidianRectButton("应用", 28, 12);
            _btnApplyCustomRes.Background = CreateLinearBrush(ColEmeraldMid, ColEmeraldDeep, 90);
            _btnApplyCustomRes.BorderBrush = FreezeBrush(Color.FromArgb(110, 130, 245, 198));
            _btnApplyCustomRes.Margin = new Thickness(6, 0, 0, 0);
            _btnApplyCustomRes.Visibility = Visibility.Collapsed;
            _btnApplyCustomRes.Click += OnApplyCustomResClicked;
            DockPanel.SetDock(_btnApplyCustomRes, Dock.Right);
            customRow.Children.Add(_btnApplyCustomRes);

            var customResWrap = new Border {
                Height = 28,
                CornerRadius = new CornerRadius(8),
                Background = FreezeBrush(Color.FromArgb(164, 3, 6, 5)),
                BorderBrush = FreezeBrush(Color.FromArgb(100, 44, 230, 155)),
                BorderThickness = new Thickness(1),
                Padding = new Thickness(8, 0, 8, 0),
                Visibility = Visibility.Collapsed
            };
            _txtCustomRes = new TextBox {
                FontFamily = FontMono,
                FontSize = 11.5,
                Foreground = FreezeBrush(ColPlat1),
                Background = Brushes.Transparent,
                BorderThickness = new Thickness(0),
                CaretBrush = FreezeBrush(ColEmeraldBright),
                SelectionBrush = FreezeBrush(Color.FromArgb(120, 20, 140, 94)),
                VerticalContentAlignment = VerticalAlignment.Center,
                Text = _deskWidth + "x" + _deskHeight
            };
            _txtCustomRes.IsVisibleChanged += delegate {
                // Keep wrapper synced if _txtCustomRes visibility is toggled directly
            };
            _txtCustomRes.KeyDown += delegate(object s, KeyEventArgs ke) {
                if (ke.Key == Key.Enter) {
                    ke.Handled = true;
                    OnApplyCustomResClicked(s, EventArgs.Empty);
                }
            };
            customResWrap.Child = _txtCustomRes;
            _pnlCustomResWrap = customResWrap;
            customRow.Children.Add(customResWrap);
            dispCol.Children.Add(customRow);

            _lblDisplayHint = new TextBlock {
                Text = FormatDisplayModeHintStatic(_displayMode, _deskWidth, _deskHeight),
                FontSize = 10.5,
                Foreground = FreezeBrush(ColPlat3),
                TextWrapping = TextWrapping.Wrap,
                Margin = new Thickness(0, 6, 0, 0)
            };
            dispCol.Children.Add(_lblDisplayHint);
            Grid.SetColumn(dispCol, 0);
            ctrlGrid.Children.Add(dispCol);

            // Right sub-col: Native KBM
            var kbmWrap = new Border {
                BorderBrush = FreezeBrush(Color.FromArgb(26, 210, 240, 228)),
                BorderThickness = new Thickness(1, 0, 0, 0),
                Padding = new Thickness(14, 0, 0, 0)
            };
            var kbmCol = new StackPanel();
            var kbmHdr = new DockPanel { Margin = new Thickness(0, 0, 0, 8) };
            var lblCoexist = new TextBlock { Text = "共存手柄", FontSize = 10, Foreground = FreezeBrush(ColPlat3), VerticalAlignment = VerticalAlignment.Center };
            DockPanel.SetDock(lblCoexist, Dock.Right);
            kbmHdr.Children.Add(lblCoexist);
            kbmHdr.Children.Add(new TextBlock { Text = "原生键鼠（免手柄）", FontSize = 12, FontWeight = FontWeights.SemiBold, Foreground = FreezeBrush(ColPlat1) });
            kbmCol.Children.Add(kbmHdr);

            // Mouse sensitivity numeric + slider
            var sensTop = new DockPanel { Margin = new Thickness(0, 0, 0, 5) };
            var sensValWrap = new StackPanel { Orientation = Orientation.Horizontal, VerticalAlignment = VerticalAlignment.Center };
            var sensBoxWrap = new Border {
                Width = 52,
                Height = 24,
                CornerRadius = new CornerRadius(7),
                Background = FreezeBrush(Color.FromArgb(164, 3, 6, 5)),
                BorderBrush = FreezeBrush(Color.FromArgb(46, 210, 240, 228)),
                BorderThickness = new Thickness(1)
            };
            _txtMouseSens = new TextBox {
                FontFamily = FontMono,
                FontSize = 11.5,
                Foreground = FreezeBrush(ColPlat1),
                Background = Brushes.Transparent,
                BorderThickness = new Thickness(0),
                CaretBrush = FreezeBrush(ColEmeraldBright),
                SelectionBrush = FreezeBrush(Color.FromArgb(120, 20, 140, 94)),
                TextAlignment = TextAlignment.Center,
                VerticalContentAlignment = VerticalAlignment.Center,
                Text = "0.07"
            };
            _txtMouseSens.LostFocus += OnMouseSensTextCommitted;
            _txtMouseSens.KeyDown += delegate(object s, KeyEventArgs ke) {
                if (ke.Key == Key.Enter) {
                    OnMouseSensTextCommitted(s, EventArgs.Empty);
                    ke.Handled = true;
                }
            };
            sensBoxWrap.Child = _txtMouseSens;
            sensValWrap.Children.Add(sensBoxWrap);
            sensValWrap.Children.Add(new TextBlock {
                Text = " °/格",
                FontSize = 10.5,
                Foreground = FreezeBrush(ColPlat3),
                VerticalAlignment = VerticalAlignment.Center
            });
            DockPanel.SetDock(sensValWrap, Dock.Right);
            sensTop.Children.Add(sensValWrap);
            sensTop.Children.Add(new TextBlock { Text = "鼠标灵敏度", FontSize = 11.5, Foreground = FreezeBrush(ColPlat2), VerticalAlignment = VerticalAlignment.Center });
            kbmCol.Children.Add(sensTop);

            _sldMouseSens = CreateEmeraldSlider(0.01, 1.00, 0.07);
            _sldMouseSens.Margin = new Thickness(0, 0, 0, 10);
            _sldMouseSens.ValueChanged += OnMouseSensSliderChanged;
            kbmCol.Children.Add(_sldMouseSens);

            // Invert Y iOS toggle
            var invRow = new DockPanel();
            _chkInvertY = CreateIosToggleSwitch(false);
            _chkInvertY.Checked += OnKbmPrefsUiChanged;
            _chkInvertY.Unchecked += OnKbmPrefsUiChanged;
            DockPanel.SetDock(_chkInvertY, Dock.Right);
            invRow.Children.Add(_chkInvertY);
            invRow.Children.Add(new TextBlock { Text = "反转鼠标 Y 轴", FontSize = 11.5, Foreground = FreezeBrush(ColPlat2), VerticalAlignment = VerticalAlignment.Center });
            kbmCol.Children.Add(invRow);

            kbmWrap.Child = kbmCol;
            Grid.SetColumn(kbmWrap, 1);
            ctrlGrid.Children.Add(kbmWrap);
            secCtrl.Children.Add(ctrlGrid);

            DockPanel.SetDock(secCtrl, Dock.Top);
            leftDock.Children.Add(secCtrl);

            // Bottom Auto-Update Strip
            var updWrap = new Border {
                BorderBrush = FreezeBrush(Color.FromArgb(26, 210, 240, 228)),
                BorderThickness = new Thickness(0, 1, 0, 0),
                Padding = new Thickness(0, 11, 0, 0)
            };
            var updRow = new DockPanel { LastChildFill = true };

            var updBtns = new StackPanel { Orientation = Orientation.Horizontal, VerticalAlignment = VerticalAlignment.Center };
            _btnApplyUpdate = CreateObsidianRectButton("↻ 重启更新", 28, 11);
            _btnApplyUpdate.Background = CreateLinearBrush(ColEmeraldMid, ColEmeraldDeep, 90);
            _btnApplyUpdate.BorderBrush = FreezeBrush(Color.FromArgb(140, 130, 245, 198));
            _btnApplyUpdate.Foreground = FreezeBrush(Colors.White);
            _btnApplyUpdate.Margin = new Thickness(0, 0, 6, 0);
            _btnApplyUpdate.Visibility = Visibility.Collapsed;
            _btnApplyUpdate.Click += OnApplyUpdateClicked;

            _btnCheckUpdate = CreateObsidianRectButton("检查更新", 28, 12);
            _btnCheckUpdate.Click += OnCheckUpdateClicked;

            updBtns.Children.Add(_btnApplyUpdate);
            updBtns.Children.Add(_btnCheckUpdate);
            DockPanel.SetDock(updBtns, Dock.Right);
            updRow.Children.Add(updBtns);

            var updLeft = new StackPanel { Orientation = Orientation.Horizontal, VerticalAlignment = VerticalAlignment.Center };
            _chkAutoUpdate = CreateIosToggleSwitch(true);
            _chkAutoUpdate.Margin = new Thickness(0, 0, 8, 0);
            _chkAutoUpdate.Checked += OnAutoUpdateCheckedChanged;
            _chkAutoUpdate.Unchecked += OnAutoUpdateCheckedChanged;
            updLeft.Children.Add(_chkAutoUpdate);
            updLeft.Children.Add(new TextBlock {
                Text = "自动更新",
                FontSize = 12,
                FontWeight = FontWeights.SemiBold,
                Foreground = FreezeBrush(ColPlat1),
                VerticalAlignment = VerticalAlignment.Center,
                Margin = new Thickness(0, 0, 9, 0)
            });
            _lblUpdateStatus = new TextBlock {
                Text = string.Format("当前版本：{0}", _version),
                FontSize = 11.5,
                Foreground = FreezeBrush(ColPlat2),
                VerticalAlignment = VerticalAlignment.Center,
                TextTrimming = TextTrimming.CharacterEllipsis,
                MaxWidth = 225
            };
            updLeft.Children.Add(_lblUpdateStatus);
            updRow.Children.Add(updLeft);
            updWrap.Child = updRow;

            DockPanel.SetDock(updWrap, Dock.Bottom);
            leftDock.Children.Add(updWrap);

            Grid.SetColumn(leftDock, 0);
            cols.Children.Add(leftDock);

            // RIGHT COLUMN: 4-Row Hardware Diagnostics + Config Error Banner + Footer
            var rightBorder = new Border {
                BorderBrush = FreezeBrush(Color.FromArgb(26, 210, 240, 228)),
                BorderThickness = new Thickness(1, 0, 0, 0),
                Background = FreezeBrush(Color.FromArgb(72, 4, 7, 6)),
                Padding = new Thickness(22, 18, 22, 16)
            };
            var rightDock = new DockPanel { LastChildFill = false };

            // Hardware Header + 4 Clean Hairline Rows
            var hwStack = new StackPanel();
            var hwHdr = new DockPanel { Margin = new Thickness(0, 0, 0, 6) };
            _lblHwSummaryBadge = new TextBlock {
                Text = "检测中…",
                FontFamily = FontMono,
                FontSize = 10.5,
                FontWeight = FontWeights.Bold,
                Foreground = FreezeBrush(ColPlat2)
            };
            DockPanel.SetDock(_lblHwSummaryBadge, Dock.Right);
            hwHdr.Children.Add(_lblHwSummaryBadge);
            hwHdr.Children.Add(CreateKickerText("03 // 环境与硬件检测", 0));
            hwStack.Children.Add(hwHdr);

            hwStack.Children.Add(CreateHardwareRow("显卡信息", "正在检测显卡与 D3D12 能力…", out _lblGpuTitle, out _lblGpuInfo, out _lblGpuBadge, true));
            hwStack.Children.Add(CreateHardwareRow("处理器", "正在检测 CPU 型号与指令集…", out _lblCpuTitle, out _lblCpuInfo, out _lblCpuBadge, true));
            hwStack.Children.Add(CreateHardwareRow("系统内存", "正在检测…", out _lblRamTitle, out _lblRamInfo, out _lblRamBadge, true));
            hwStack.Children.Add(CreateHardwareRow("磁盘空间", "正在检测…", out _lblDiskTitle, out _lblDiskInfo, out _lblDiskBadge, false));

            // Error banner inside Config page (always readable when error present)
            _pnlConfigError = new Border {
                Visibility = Visibility.Collapsed,
                CornerRadius = new CornerRadius(10),
                Padding = new Thickness(11, 8, 11, 8),
                Margin = new Thickness(0, 10, 0, 0),
                Background = FreezeBrush(Color.FromArgb(204, 56, 13, 19)),
                BorderBrush = FreezeBrush(Color.FromArgb(145, 248, 113, 113)),
                BorderThickness = new Thickness(1)
            };
            _lblError = new TextBlock {
                Foreground = FreezeBrush(Color.FromRgb(254, 215, 215)),
                FontSize = 11,
                TextWrapping = TextWrapping.Wrap
            };
            _pnlConfigError.Child = _lblError;
            hwStack.Children.Add(_pnlConfigError);

            DockPanel.SetDock(hwStack, Dock.Top);
            rightDock.Children.Add(hwStack);

            // Right Footer
            var rFoot = new Border {
                BorderBrush = FreezeBrush(Color.FromArgb(26, 210, 240, 228)),
                BorderThickness = new Thickness(0, 1, 0, 0),
                Padding = new Thickness(0, 11, 0, 0)
            };
            var rfRow = new DockPanel();
            _btnConfigBack = CreatePrimaryCtaButton("返回启动舞台", false);
            _btnConfigBack.Height = 33;
            _btnConfigBack.Padding = new Thickness(18, 0, 18, 0);
            _btnConfigBack.FontSize = 12;
            _btnConfigBack.Click += delegate { SwitchTab(LauncherTab.Home, true); };
            DockPanel.SetDock(_btnConfigBack, Dock.Right);
            rfRow.Children.Add(_btnConfigBack);

            rfRow.Children.Add(new TextBlock {
                Text = "配置自动保存至 launcher_prefs.txt",
                FontSize = 10.5,
                Foreground = FreezeBrush(ColPlat3),
                VerticalAlignment = VerticalAlignment.Center,
                TextTrimming = TextTrimming.CharacterEllipsis
            });
            rFoot.Child = rfRow;
            DockPanel.SetDock(rFoot, Dock.Bottom);
            rightDock.Children.Add(rFoot);

            rightBorder.Child = rightDock;
            Grid.SetColumn(rightBorder, 1);
            cols.Children.Add(rightBorder);

            SetGlassCardContent(sheet, cols);
            wrap.Children.Add(sheet);
            return wrap;
        }

        // =========================================================================
        // Layer 2C: Full Monospace Log Cabin
        // =========================================================================
        private Grid BuildLogView() {
            var wrap = new Grid { Margin = new Thickness(24, 6, 24, 18) };
            var sheet = CreateObsidianGlassCard(22, new Thickness(22, 16, 22, 16));
            var dock = new DockPanel { LastChildFill = true };

            // Top bar
            var hdr = new DockPanel { Margin = new Thickness(0, 0, 0, 10) };
            var rightBtns = new StackPanel { Orientation = Orientation.Horizontal, VerticalAlignment = VerticalAlignment.Center };

            _btnLogFoldToggle = CreateGhostPillButton("折叠为精简日志", 28, 11);
            _btnLogFoldToggle.Margin = new Thickness(0, 0, 7, 0);
            _btnLogFoldToggle.Click += delegate {
                _logCompactTail = !_logCompactTail;
                _btnLogFoldToggle.Content = _logCompactTail ? "展开完整日志" : "折叠为精简日志";
                RefreshLogTextBoxDisplay();
            };

            _btnLogExport = CreateGhostPillButton("导出日志", 28, 11);
            _btnLogExport.Margin = new Thickness(0, 0, 7, 0);
            _btnLogExport.Click += OnExportLogsClicked;

            var btnBack = CreateGhostPillButton("返回启动舞台", 28, 11);
            btnBack.Click += delegate { SwitchTab(LauncherTab.Home, true); };

            rightBtns.Children.Add(_btnLogFoldToggle);
            rightBtns.Children.Add(_btnLogExport);
            rightBtns.Children.Add(btnBack);
            DockPanel.SetDock(rightBtns, Dock.Right);
            hdr.Children.Add(rightBtns);

            _lblLogPathHeader = new TextBlock {
                Text = "LIVE TELEMETRY // 转译目录\\build\\launcher.log",
                FontFamily = FontMono,
                FontSize = 11,
                Foreground = FreezeBrush(ColEmeraldPale),
                VerticalAlignment = VerticalAlignment.Center,
                TextTrimming = TextTrimming.CharacterEllipsis
            };
            hdr.Children.Add(_lblLogPathHeader);
            DockPanel.SetDock(hdr, Dock.Top);
            dock.Children.Add(hdr);

            // Footer strip
            var foot = new DockPanel { Margin = new Thickness(0, 10, 0, 0) };
            _lblLogFooterStatus = new TextBlock {
                Text = "就绪 · 实时日志自动落盘至 launcher.log",
                FontSize = 11,
                Foreground = FreezeBrush(ColPlat2),
                VerticalAlignment = VerticalAlignment.Center
            };
            foot.Children.Add(_lblLogFooterStatus);
            DockPanel.SetDock(foot, Dock.Bottom);
            dock.Children.Add(foot);

            // Monospace read-only scrollable log box
            var logFrame = new Border {
                CornerRadius = new CornerRadius(12),
                Background = FreezeBrush(Color.FromArgb(196, 2, 5, 4)),
                BorderBrush = FreezeBrush(Color.FromArgb(30, 210, 240, 228)),
                BorderThickness = new Thickness(1),
                Padding = new Thickness(4)
            };
            _txtLog = new TextBox {
                IsReadOnly = true,
                AcceptsReturn = true,
                TextWrapping = TextWrapping.NoWrap,
                VerticalScrollBarVisibility = ScrollBarVisibility.Auto,
                HorizontalScrollBarVisibility = ScrollBarVisibility.Auto,
                FontFamily = FontMono,
                FontSize = 11.5,
                Background = Brushes.Transparent,
                BorderThickness = new Thickness(0),
                Foreground = FreezeBrush(Color.FromRgb(220, 236, 228)),
                CaretBrush = FreezeBrush(ColEmeraldBright),
                SelectionBrush = FreezeBrush(Color.FromArgb(120, 20, 140, 94)),
                Padding = new Thickness(10, 8, 10, 8)
            };
            ApplyDarkScrollBarResources(_txtLog);
            logFrame.Child = _txtLog;
            dock.Children.Add(logFrame);

            SetGlassCardContent(sheet, dock);
            wrap.Children.Add(sheet);
            return wrap;
        }

        // =========================================================================
        // Layer 3: Frosted Modal Overlay (操作表与配置要求)
        // =========================================================================
        private Grid BuildHelpModalOverlay() {
            var backdrop = new Grid {
                Visibility = Visibility.Collapsed,
                Opacity = 0.0,
                Background = FreezeBrush(Color.FromArgb(196, 2, 5, 4))
            };
            backdrop.MouseLeftButtonDown += delegate(object s, MouseButtonEventArgs e) {
                if (e.OriginalSource == backdrop) {
                    SetHelpModalVisible(false, true);
                }
            };

            _helpModalScale = new ScaleTransform(0.94, 0.94);
            _helpModalCard = new Border {
                Width = 760,
                Height = 472,
                CornerRadius = new CornerRadius(20),
                Padding = new Thickness(24, 20, 24, 18),
                Background = CreateLinearBrush(Color.FromArgb(242, 16, 26, 22), Color.FromArgb(248, 6, 10, 8), 160),
                BorderBrush = FreezeBrush(Color.FromArgb(60, 210, 240, 228)),
                BorderThickness = new Thickness(1),
                RenderTransformOrigin = new Point(0.5, 0.5),
                RenderTransform = _helpModalScale,
                Effect = new DropShadowEffect { Color = Colors.Black, BlurRadius = 48, ShadowDepth = 16, Opacity = 0.72 }
            };

            var dock = new DockPanel { LastChildFill = true };

            // Modal Header
            var head = new DockPanel { Margin = new Thickness(0, 0, 0, 14) };
            var btnClose = CreateGhostPillButton("关闭", 28, 14);
            btnClose.Click += delegate { SetHelpModalVisible(false, true); };
            DockPanel.SetDock(btnClose, Dock.Right);
            head.Children.Add(btnClose);

            var titleStack = new StackPanel();
            titleStack.Children.Add(new TextBlock {
                Text = string.Format("操作表与配置要求 ({0})", _version),
                FontSize = 15.5,
                FontWeight = FontWeights.Bold,
                Foreground = FreezeBrush(ColPlat1)
            });
            titleStack.Children.Add(new TextBlock {
                Text = "doomsday · 全量原生键鼠（免手柄可玩，与 Xbox 手柄无缝共存）+ 当前版本实测硬件口径",
                FontSize = 11,
                Foreground = FreezeBrush(ColPlat2),
                Margin = new Thickness(0, 2, 0, 0)
            });
            head.Children.Add(titleStack);
            DockPanel.SetDock(head, Dock.Top);
            dock.Children.Add(head);

            // Footer note
            var foot = new Border {
                BorderBrush = FreezeBrush(Color.FromArgb(26, 210, 240, 228)),
                BorderThickness = new Thickness(0, 1, 0, 0),
                Padding = new Thickness(0, 10, 0, 0),
                Margin = new Thickness(0, 12, 0, 0)
            };
            foot.Child = new TextBlock {
                Text = "键鼠灵敏度、反转 Y 轴、提示图标与全部自定义改键均已并入游戏原生“设置 → 控制方案 → 键盘鼠标”；完整说明见根目录 使用教程.txt。",
                FontSize = 11,
                Foreground = FreezeBrush(ColPlat3)
            };
            DockPanel.SetDock(foot, Dock.Bottom);
            dock.Children.Add(foot);

            // Dual-column body
            var body = new Grid();
            body.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1.04, GridUnitType.Star) });
            body.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(0.96, GridUnitType.Star) });

            var leftCol = new StackPanel { Margin = new Thickness(0, 0, 18, 0) };
            leftCol.Children.Add(CreateKickerText("01 // 当前版本配置要求", 8));
            leftCol.Children.Add(CreateReqRow("操作系统", "64 位 Windows 10 2004 (19041)+ / Windows 11（推荐 Win11 22H2+，随包附带 Agility SDK，需驱动支持增强屏障）"));
            leftCol.Children.Add(CreateReqRow("处理器", "AVX2/FMA/F16C/BMI1/2/ADX/AES-NI（Intel 6 代+ / Ryzen 1000+，Zen 2+ 原生优化）"));
            leftCol.Children.Add(CreateReqRow("显卡驱动", "AMD RX 6000/7000/9000（RX 9070 实测可玩）；N 卡当前仍无法正常进入游戏（可尝试但可能卡顿/花屏，修复进行中）"));
            leftCol.Children.Add(CreateReqRow("显存容量", "最低 12 GB，推荐 16 GB+（1440p 实测约 8.6–9.9 GiB；8 GB 显存低于最低配置，1440p 可能被保护性终止，建议 1080p 或更高显存显卡）"));
            leftCol.Children.Add(CreateReqRow("系统内存", "最低 16 GB（需 ≥16 GB 页面文件），强烈推荐 32 GB"));
            leftCol.Children.Add(CreateReqRow("磁盘与依赖", "转译目标盘预留 ≥ 320 GB（推荐 SSD）；零额外运行库，自动更新不触碰转译目录"));
            Grid.SetColumn(leftCol, 0);
            body.Children.Add(leftCol);

            var rightWrap = new Border {
                BorderBrush = FreezeBrush(Color.FromArgb(26, 210, 240, 228)),
                BorderThickness = new Thickness(1, 0, 0, 0),
                Padding = new Thickness(18, 0, 0, 0)
            };
            var rightCol = new StackPanel();
            rightCol.Children.Add(CreateKickerText("02 // 全量原生键鼠操作表（游戏内可改键）", 8));
            rightCol.Children.Add(CreateKeycapRow(new[] { "W", "A", "S", "D" }, "步行移动 / 载具驾驶 / 菜单方向"));
            rightCol.Children.Add(CreateKeycapRow(new[] { "Shift", "Space" }, "奔跑 / 跳跃 / 载具手刹 / 长按跳播过场"));
            rightCol.Children.Add(CreateKeycapRow(new[] { "左键", "右键" }, "射击开火 / 瞄准（滚轮切武器、Tab 武器轮）"));
            rightCol.Children.Add(CreateKeycapRow(new[] { "E", "F", "R" }, "交互 / 上下车 / 换弹（H 车灯/车顶）"));
            rightCol.Children.Add(CreateKeycapRow(new[] { "Q", "C", "V" }, "掩体 / 蹲伏 / 切换视角（M 大地图拖拽缩放）"));
            rightCol.Children.Add(CreateKeycapRow(new[] { "Esc", "P" }, "暂停菜单（设置 → 控制方案 → 键盘鼠标改键）"));
            rightCol.Children.Add(CreateKeycapRow(new[] { "Alt", "Enter" }, "无边框全屏 ↔ 窗口切换"));
            rightCol.Children.Add(CreateKeycapRow(new[] { "F9" }, "问题标记（15 秒回放 + 截屏 + 遥测）"));
            rightCol.Children.Add(CreateKeycapRow(new[] { "F10" }, "性能监控 OSD 开关"));
            rightCol.Children.Add(CreateKeycapRow(new[] { "Alt", "F4" }, "安全退出并归档日志"));
            rightWrap.Child = rightCol;
            Grid.SetColumn(rightWrap, 1);
            body.Children.Add(rightWrap);

            dock.Children.Add(body);
            _helpModalCard.Child = dock;
            backdrop.Children.Add(_helpModalCard);
            return backdrop;
        }

        // =========================================================================
        // Cinema-Grade Heavy-Damped Animations & Pause Controller
        // =========================================================================
        private void BuildAmbientStoryboards() {
            // 1. 8-second gentle corona breathing (capped at 30 fps for negligible idle CPU/GPU)
            _sbAmbientBreath = new Storyboard { RepeatBehavior = RepeatBehavior.Forever, AutoReverse = true };
            Timeline.SetDesiredFrameRate(_sbAmbientBreath, 30);

            var opAnim = new DoubleAnimation(0.20, 0.36, new Duration(TimeSpan.FromSeconds(4.0))) {
                EasingFunction = new SineEase { EasingMode = EasingMode.EaseInOut }
            };
            Storyboard.SetTarget(opAnim, _coronaOuter);
            Storyboard.SetTargetProperty(opAnim, new PropertyPath(UIElement.OpacityProperty));
            _sbAmbientBreath.Children.Add(opAnim);

            var sxAnim = new DoubleAnimation(0.985, 1.03, new Duration(TimeSpan.FromSeconds(4.0))) {
                EasingFunction = new SineEase { EasingMode = EasingMode.EaseInOut }
            };
            Storyboard.SetTarget(sxAnim, _coronaOuter);
            Storyboard.SetTargetProperty(sxAnim, new PropertyPath("(UIElement.RenderTransform).(ScaleTransform.ScaleX)"));
            _sbAmbientBreath.Children.Add(sxAnim);

            var syAnim = new DoubleAnimation(0.985, 1.03, new Duration(TimeSpan.FromSeconds(4.0))) {
                EasingFunction = new SineEase { EasingMode = EasingMode.EaseInOut }
            };
            Storyboard.SetTarget(syAnim, _coronaOuter);
            Storyboard.SetTargetProperty(syAnim, new PropertyPath("(UIElement.RenderTransform).(ScaleTransform.ScaleY)"));
            _sbAmbientBreath.Children.Add(syAnim);

            // 2. 38-second ultra-slow rim rotation
            _sbAmbientSpin = new Storyboard { RepeatBehavior = RepeatBehavior.Forever };
            Timeline.SetDesiredFrameRate(_sbAmbientSpin, 30);
            var spinAnim = new DoubleAnimation(0.0, 360.0, new Duration(TimeSpan.FromSeconds(38.0)));
            Storyboard.SetTarget(spinAnim, _rimEllipse);
            Storyboard.SetTargetProperty(spinAnim, new PropertyPath("(UIElement.RenderTransform).(RotateTransform.Angle)"));
            _sbAmbientSpin.Children.Add(spinAnim);
        }

        internal void SetWindowActiveForTest(bool active) {
            _isWindowActive = active;
            UpdateAmbientAnimationState();
        }

        internal void SetGameRunningState(bool running) {
            _isGameRunning = running;
            RunOnUi(UpdateAmbientAnimationState);
        }

        internal void UpdateAmbientAnimationState() {
            if (_sbAmbientBreath == null || _sbAmbientSpin == null || _isClosingOrClosed) return;
            bool isMin = (this.WindowState == WindowState.Minimized);
            bool shouldRun = ShouldRunAmbientAnimationStatic(_isWindowActive, isMin, _isGameRunning, _uiAnimationsAllowed);
            if (shouldRun) {
                if (!_ambientStarted) {
                    _sbAmbientBreath.Begin(this, true);
                    _sbAmbientSpin.Begin(this, true);
                    _ambientStarted = true;
                    _ambientPaused = false;
                } else if (_ambientPaused) {
                    _sbAmbientBreath.Resume(this);
                    _sbAmbientSpin.Resume(this);
                    _ambientPaused = false;
                }
            } else {
                if (_ambientStarted && !_ambientPaused) {
                    _sbAmbientBreath.Pause(this);
                    _sbAmbientSpin.Pause(this);
                    _ambientPaused = true;
                }
            }
        }

        private static DoubleAnimationUsingKeyFrames MakeCinemaAnim(double toValue, int ms) {
            var anim = new DoubleAnimationUsingKeyFrames();
            anim.KeyFrames.Add(new SplineDoubleKeyFrame(toValue, KeyTime.FromTimeSpan(TimeSpan.FromMilliseconds(ms)), new KeySpline(0.16, 1.0, 0.30, 1.0)));
            return anim;
        }

        internal void SwitchTab(LauncherTab tab, bool animate) {
            _currentTab = tab;
            _logExpanded = (tab == LauncherTab.Log);
            if (_btnToggleLog != null) {
                _btnToggleLog.Content = _logExpanded ? "收起日志 ▲" : "展开日志 ▼";
            }

            StyleSegButton(_btnNavHome, tab == LauncherTab.Home);
            StyleSegButton(_btnNavConfig, tab == LauncherTab.Config);
            StyleSegButton(_btnNavLog, tab == LauncherTab.Log);

            // Background Eclipse depth-of-field blur & subtle zoom when leaving Home Stage
            bool blurBg = (tab != LauncherTab.Home);
            double targetBlur = blurBg ? 22.0 : 0.0;
            double targetOp = blurBg ? 0.54 : 1.0;
            double targetScale = blurBg ? 1.05 : 1.0;

            if (animate && _uiAnimationsAllowed) {
                _eclipseBlur.BeginAnimation(BlurEffect.RadiusProperty, MakeCinemaAnim(targetBlur, 420));
                _eclipseLayer.BeginAnimation(UIElement.OpacityProperty, MakeCinemaAnim(targetOp, 420));
                _eclipseScale.BeginAnimation(ScaleTransform.ScaleXProperty, MakeCinemaAnim(targetScale, 460));
                _eclipseScale.BeginAnimation(ScaleTransform.ScaleYProperty, MakeCinemaAnim(targetScale, 460));
            } else {
                _eclipseBlur.BeginAnimation(BlurEffect.RadiusProperty, null);
                _eclipseLayer.BeginAnimation(UIElement.OpacityProperty, null);
                _eclipseScale.BeginAnimation(ScaleTransform.ScaleXProperty, null);
                _eclipseScale.BeginAnimation(ScaleTransform.ScaleYProperty, null);
                _eclipseBlur.Radius = targetBlur;
                _eclipseLayer.Opacity = targetOp;
                _eclipseScale.ScaleX = targetScale;
                _eclipseScale.ScaleY = targetScale;
            }

            SetViewVisible(_viewHome, tab == LauncherTab.Home, animate);
            SetViewVisible(_viewConfig, tab == LauncherTab.Config, animate);
            SetViewVisible(_viewLog, tab == LauncherTab.Log, animate);

            if (tab == LauncherTab.Log && _txtLog != null) {
                RefreshLogTextBoxDisplay();
                _txtLog.ScrollToEnd();
            }
        }

        private void SetViewVisible(Grid view, bool visible, bool animate) {
            if (view == null) return;
            if (visible) {
                view.Visibility = Visibility.Visible;
                if (animate && _uiAnimationsAllowed) {
                    view.Opacity = 0.0;
                    view.BeginAnimation(UIElement.OpacityProperty, MakeCinemaAnim(1.0, 320));
                } else {
                    view.BeginAnimation(UIElement.OpacityProperty, null);
                    view.Opacity = 1.0;
                }
            } else {
                view.BeginAnimation(UIElement.OpacityProperty, null);
                view.Opacity = 0.0;
                view.Visibility = Visibility.Collapsed;
            }
        }

        internal void SetHelpModalVisible(bool visible, bool animate) {
            if (_helpModalOverlay == null) return;
            if (visible) {
                _helpModalOverlay.Visibility = Visibility.Visible;
                if (animate && _uiAnimationsAllowed) {
                    _helpModalOverlay.BeginAnimation(UIElement.OpacityProperty, MakeCinemaAnim(1.0, 280));
                    _helpModalScale.BeginAnimation(ScaleTransform.ScaleXProperty, MakeCinemaAnim(1.0, 340));
                    _helpModalScale.BeginAnimation(ScaleTransform.ScaleYProperty, MakeCinemaAnim(1.0, 340));
                } else {
                    _helpModalOverlay.BeginAnimation(UIElement.OpacityProperty, null);
                    _helpModalScale.BeginAnimation(ScaleTransform.ScaleXProperty, null);
                    _helpModalScale.BeginAnimation(ScaleTransform.ScaleYProperty, null);
                    _helpModalOverlay.Opacity = 1.0;
                    _helpModalScale.ScaleX = 1.0;
                    _helpModalScale.ScaleY = 1.0;
                }
            } else {
                _helpModalOverlay.BeginAnimation(UIElement.OpacityProperty, null);
                _helpModalOverlay.Opacity = 0.0;
                _helpModalOverlay.Visibility = Visibility.Collapsed;
            }
        }

        // =========================================================================
        // Visual State Synchronization Helpers
        // =========================================================================
        private void SetConvertingVisualMode(bool active) {
            _isConvertingVisualMode = active;
            if (_titleHeroLarge != null) _titleHeroLarge.Visibility = active ? Visibility.Collapsed : Visibility.Visible;
            if (_titleHeroCompact != null) _titleHeroCompact.Visibility = active ? Visibility.Visible : Visibility.Collapsed;
            if (_pnlConvertingReadout != null) _pnlConvertingReadout.Visibility = active ? Visibility.Visible : Visibility.Collapsed;
            if (_lblHomeSubtitle != null) _lblHomeSubtitle.Visibility = active ? Visibility.Collapsed : Visibility.Visible;
            if (_telemetryStrip != null) _telemetryStrip.Visibility = active ? Visibility.Collapsed : Visibility.Visible;
            if (_pnlInlineLog != null) _pnlInlineLog.Visibility = active ? Visibility.Visible : Visibility.Collapsed;
        }

        private void UpdateStepFilamentsUi(double[] stepProgressSnapshot, string[] activeLabelsSnapshot) {
            for (int s = 1; s <= TotalSteps; s++) {
                double frac = 0.0;
                if (stepProgressSnapshot != null && s < stepProgressSnapshot.Length) {
                    frac = Math.Max(0.0, Math.Min(1.0, stepProgressSnapshot[s]));
                }
                bool active = activeLabelsSnapshot != null && s < activeLabelsSnapshot.Length && !string.IsNullOrEmpty(activeLabelsSnapshot[s]);
                bool done = frac >= 0.999;

                ColumnDefinition cFill = _filFillCols[s];
                ColumnDefinition cRest = _filRestCols[s];
                TextBlock lbl = _filNames[s];
                TextBlock tag = _filTags[s];
                if (cFill == null || cRest == null || lbl == null || tag == null) continue;

                cFill.Width = new GridLength(frac, GridUnitType.Star);
                cRest.Width = new GridLength(Math.Max(0.0, 1.0 - frac), GridUnitType.Star);

                if (done) {
                    lbl.Foreground = FreezeBrush(Color.FromArgb(204, 184, 245, 220));
                    lbl.FontWeight = FontWeights.Normal;
                    tag.Text = "✓";
                    tag.Foreground = FreezeBrush(ColEmeraldBright);
                } else if (active || frac > 0.005) {
                    lbl.Foreground = FreezeBrush(ColEmeraldBright);
                    lbl.FontWeight = FontWeights.Bold;
                    tag.Text = string.Format(CultureInfo.InvariantCulture, "{0:F0}%", frac * 100.0);
                    tag.Foreground = FreezeBrush(ColEmeraldBright);
                } else {
                    lbl.Foreground = FreezeBrush(ColPlat3);
                    lbl.FontWeight = FontWeights.Normal;
                    tag.Text = "";
                }
            }
        }

        private void RefreshHomeTelemetryStrip() {
            if (_lblTelGpu == null) return;
            // GPU short summary
            if (_adapter == null) {
                _lblTelGpu.Text = "显卡检测中…";
            } else if (!string.IsNullOrEmpty(_adapter.ProbeError)) {
                _lblTelGpu.Text = "显卡异常";
            } else {
                string shortGpu = ShortenGpuName(_adapter.Name);
                string vram = _adapter.VramMb > 0 ? string.Format(CultureInfo.InvariantCulture, " {0:F0}GB", _adapter.VramMb / 1024.0) : "";
                string wave = _adapter.Wave > 0 ? (" Wave" + _adapter.Wave) : "";
                _lblTelGpu.Text = shortGpu + vram + wave;
            }
            // CPU short summary
            if (_cpu == null || !_cpu.Parsed) {
                _lblTelCpu.Text = "CPU 未检";
            } else {
                string shortCpu = ShortenCpuName(string.IsNullOrEmpty(_cpu.Brand) ? _cpu.Vendor : _cpu.Brand);
                string prof = string.Equals(_cpu.Profile, "native-zen2", StringComparison.OrdinalIgnoreCase) ? " Zen 2+" : " 兼容版";
                _lblTelCpu.Text = shortCpu + prof;
            }
            // RAM short summary
            ulong tp, ap, tpf, apf;
            if (NativeWin32.ProbeSystemMemory(out tp, out ap, out tpf, out apf) && tp > 0) {
                _lblTelRam.Text = string.Format(CultureInfo.InvariantCulture, "{0:F0} GB RAM", tp / (1024.0 * 1024.0 * 1024.0));
            } else {
                _lblTelRam.Text = "内存未检";
            }
            // Disk short summary
            if (!_outputValid || string.IsNullOrEmpty(_outputDir)) {
                _lblTelDisk.Text = "待选转译目录";
            } else {
                try {
                    string rootP = System.IO.Path.GetPathRoot(_outputDir);
                    double freeGb = new DriveInfo(rootP).AvailableFreeSpace / (1024.0 * 1024.0 * 1024.0);
                    string k = (!string.IsNullOrEmpty(_targetDriveKind) && _targetDriveKind != "Unknown") ? (" " + _targetDriveKind) : "";
                    _lblTelDisk.Text = string.Format(CultureInfo.InvariantCulture, "{0}{1} {2:F1} GB", rootP, k, freeGb);
                } catch {
                    _lblTelDisk.Text = "磁盘未检";
                }
            }
            // Resolution & KBM short summary
            string canon;
            int rw, rh;
            string rerr;
            if (TryParseDisplayModeStatic(_displayMode, out canon, out rw, out rh, out rerr) && canon != DefaultDisplayMode) {
                bool isWin = rw < _deskWidth || rh < _deskHeight;
                _lblTelRes.Text = string.Format(CultureInfo.InvariantCulture, "{0}×{1} {2}", rw, rh, isWin ? "窗口" : "无边框");
                if (_lblDisplayModeBadge != null) _lblDisplayModeBadge.Text = isWin ? "窗口模式" : "无边框全屏";
            } else {
                _lblTelRes.Text = string.Format(CultureInfo.InvariantCulture, "{0}×{1} 无边框", _deskWidth, _deskHeight);
                if (_lblDisplayModeBadge != null) _lblDisplayModeBadge.Text = "无边框全屏";
            }
            _lblTelKbm.Text = string.Format(CultureInfo.InvariantCulture, "键鼠 {0:F2}°", _mouseSensDegPerCount);

            // Overall hardware dot & Config summary badge
            int errs = 0, warns = 0, oks = 0;
            UiSemanticTone[] tones = new UiSemanticTone[] { _gpuTone, _cpuTone, _ramTone, _diskTone };
            for (int i = 0; i < tones.Length; i++) {
                if (tones[i] == UiSemanticTone.Error) errs++;
                else if (tones[i] == UiSemanticTone.Warning) warns++;
                else if (tones[i] == UiSemanticTone.Success) oks++;
            }
            Color dotCol = errs > 0 ? ColErr : (warns > 0 ? ColWarn : ColEmeraldBright);
            if (_telemetryDot != null) _telemetryDot.Fill = FreezeBrush(dotCol);
            if (_navHomeDot != null) _navHomeDot.Fill = FreezeBrush(_hasActiveError ? ColErr : dotCol);
            if (_lblHwSummaryBadge != null) {
                if (errs > 0) {
                    _lblHwSummaryBadge.Text = string.Format("{0}/4 异常", errs);
                    _lblHwSummaryBadge.Foreground = FreezeBrush(ColErr);
                } else if (warns > 0) {
                    _lblHwSummaryBadge.Text = string.Format("{0}/4 通过 · {1} 提醒", oks + warns, warns);
                    _lblHwSummaryBadge.Foreground = FreezeBrush(ColWarn);
                } else {
                    _lblHwSummaryBadge.Text = string.Format("{0}/4 PASS", oks);
                    _lblHwSummaryBadge.Foreground = FreezeBrush(ColEmeraldBright);
                }
            }
        }

        private static string ShortenGpuName(string name) {
            if (string.IsNullOrEmpty(name)) return "未知显卡";
            string s = name.Replace("AMD Radeon ", "").Replace("NVIDIA GeForce ", "").Replace("(TM)", "").Replace("(R)", "").Trim();
            return s.Length > 18 ? s.Substring(0, 18) : s;
        }

        private static string ShortenCpuName(string name) {
            if (string.IsNullOrEmpty(name)) return "未知 CPU";
            string s = name.Replace("AMD Ryzen ", "Ryzen ").Replace("Intel(R) Core(TM) ", "").Replace(" Processor", "").Replace(" 8-Core", "").Replace(" 12-Core", "").Replace(" 16-Core", "").Trim();
            return s.Length > 16 ? s.Substring(0, 16) : s;
        }

        private void RefreshInlineLogPreview() {
            if (_lblInlineLog1 == null) return;
            string[] lines = _recentLogs.ToArray();
            int n = lines.Length;
            SetStyledInlineLogLine(_lblInlineLog1, n >= 3 ? lines[n - 3] : "");
            SetStyledInlineLogLine(_lblInlineLog2, n >= 2 ? lines[n - 2] : "");
            SetStyledInlineLogLine(_lblInlineLog3, n >= 1 ? lines[n - 1] : "");
        }

        private static void SetStyledInlineLogLine(TextBlock tb, string line) {
            if (tb == null) return;
            tb.Inlines.Clear();
            if (string.IsNullOrEmpty(line)) return;
            int idx = 0;
            // Highlight leading timestamp [HH:mm:ss] in muted titanium
            if (line.Length >= 10 && line[0] == '[' && line[9] == ']') {
                tb.Inlines.Add(new System.Windows.Documents.Run(line.Substring(0, 10)) {
                    Foreground = FreezeBrush(ColPlat3)
                });
                idx = 10;
                if (idx < line.Length && line[idx] == ' ') {
                    tb.Inlines.Add(new System.Windows.Documents.Run(" "));
                    idx++;
                }
            }
            // Highlight stage tag [STEP 1] / [DAG] / [RPF9] / [ERR]
            if (idx < line.Length && line[idx] == '[') {
                int close = line.IndexOf(']', idx + 1);
                if (close > idx && close - idx <= 20) {
                    string tag = line.Substring(idx, close - idx + 1);
                    bool isErr = tag.IndexOf("ERR", StringComparison.OrdinalIgnoreCase) >= 0;
                    tb.Inlines.Add(new System.Windows.Documents.Run(tag) {
                        Foreground = FreezeBrush(isErr ? ColErr : ColEmeraldBright),
                        FontWeight = FontWeights.SemiBold
                    });
                    idx = close + 1;
                }
            }
            if (idx < line.Length) {
                tb.Inlines.Add(new System.Windows.Documents.Run(line.Substring(idx)) {
                    Foreground = FreezeBrush(Color.FromArgb(228, 224, 238, 231))
                });
            }
        }

        private void RefreshLogTextBoxDisplay() {
            if (_txtLog == null) return;
            string[] arr = _recentLogs.ToArray();
            if (_logCompactTail && arr.Length > 12) {
                string[] tail = new string[12];
                Array.Copy(arr, arr.Length - 12, tail, 0, 12);
                _txtLog.Text = string.Join(Environment.NewLine, tail);
            } else {
                _txtLog.Text = string.Join(Environment.NewLine, arr);
            }
            if (_lblLogPathHeader != null) {
                string p = !string.IsNullOrEmpty(_launcherLogPath) ? _launcherLogPath : "转译目录\\build\\launcher.log";
                _lblLogPathHeader.Text = "LIVE TELEMETRY // " + p;
            }
            _txtLog.ScrollToEnd();
        }

        private void StylePrimaryActionButtons(bool convertEnabled, bool playReady, bool allDone, bool busy) {
            if (_btnConvert == null || _btnPlay == null) return;
            if (busy) {
                ApplyButtonPalette(_btnConvert,
                    FreezeBrush(Color.FromArgb(196, 18, 28, 24)),
                    FreezeBrush(Color.FromArgb(92, 44, 230, 155)),
                    FreezeBrush(ColEmeraldPale), false);
                ApplyButtonPalette(_btnPlay,
                    FreezeBrush(Color.FromArgb(12, 255, 255, 255)),
                    FreezeBrush(Color.FromArgb(36, 210, 240, 228)),
                    FreezeBrush(Color.FromArgb(90, 210, 240, 228)), false);
                return;
            }
            if (playReady) {
                // Hero flips to Brushed Cold Platinum-White "▶ 开始游戏"!
                ApplyButtonPalette(_btnPlay,
                    CreateLinearBrush(Color.FromRgb(238, 245, 241), Color.FromRgb(198, 214, 206), 90),
                    FreezeBrush(Colors.White),
                    FreezeBrush(Color.FromRgb(4, 8, 6)), true);
                if (convertEnabled) {
                    ApplyButtonPalette(_btnConvert,
                        CreateLinearBrush(Color.FromRgb(26, 110, 78), Color.FromRgb(12, 59, 41), 90),
                        FreezeBrush(Color.FromArgb(115, 130, 245, 198)),
                        FreezeBrush(Color.FromRgb(242, 255, 249)), false);
                } else {
                    ApplyButtonPalette(_btnConvert,
                        FreezeBrush(Color.FromArgb(14, 255, 255, 255)),
                        FreezeBrush(Color.FromArgb(36, 210, 240, 228)),
                        FreezeBrush(Color.FromArgb(130, 210, 240, 228)), false);
                }
            } else {
                // Primary is Forged Obsidian-Emerald "开始转译" / "继续转译"
                if (convertEnabled) {
                    ApplyButtonPalette(_btnConvert,
                        CreateLinearBrush(Color.FromRgb(26, 110, 78), Color.FromRgb(12, 59, 41), 90),
                        FreezeBrush(Color.FromArgb(120, 130, 245, 198)),
                        FreezeBrush(Color.FromRgb(242, 255, 249)), true);
                } else {
                    ApplyButtonPalette(_btnConvert,
                        FreezeBrush(Color.FromArgb(14, 255, 255, 255)),
                        FreezeBrush(Color.FromArgb(34, 210, 240, 228)),
                        FreezeBrush(Color.FromArgb(92, 210, 240, 228)), false);
                }
                ApplyButtonPalette(_btnPlay,
                    FreezeBrush(Color.FromArgb(12, 255, 255, 255)),
                    FreezeBrush(Color.FromArgb(34, 210, 240, 228)),
                    FreezeBrush(Color.FromArgb(90, 210, 240, 228)), false);
            }
        }

        private void UpdateTopUpdatePillVisual(string statusText, UiSemanticTone tone, bool showApplyBtn) {
            _hasStagedUpdateVisual = showApplyBtn;
            if (_btnTopUpdatePill == null) return;
            if (showApplyBtn) {
                string ver = "";
                lock (_updateStateLock) {
                    if (_stagedManifest != null) ver = _stagedManifest.Version ?? "";
                }
                if (string.IsNullOrEmpty(ver)) ver = _stagedVersionVisual;
                _btnTopUpdatePill.Content = string.IsNullOrEmpty(ver) ? "↻ 重启更新" : ("↻ 重启更新 " + ver);
                _btnTopUpdatePill.Background = FreezeBrush(Color.FromArgb(156, 14, 62, 44));
                _btnTopUpdatePill.BorderBrush = FreezeBrush(Color.FromArgb(115, 44, 230, 155));
                _btnTopUpdatePill.Foreground = FreezeBrush(ColEmeraldPale);
            } else {
                string shortText = "已是最新";
                if (!string.IsNullOrEmpty(statusText)) {
                    if (statusText.Contains("检查更新中")) shortText = "检查更新中…";
                    else if (statusText.Contains("下载中")) shortText = "下载更新中…";
                    else if (statusText.Contains("校验")) shortText = "校验更新中…";
                    else if (statusText.Contains("离线") || statusText.Contains("失败")) shortText = "离线/未更新";
                    else if (statusText.Contains("已是最新")) shortText = "已是最新";
                    else shortText = "版本 " + _version;
                }
                _btnTopUpdatePill.Content = shortText;
                _btnTopUpdatePill.Background = FreezeBrush(Color.FromArgb(148, 14, 22, 18));
                _btnTopUpdatePill.BorderBrush = FreezeBrush(Color.FromArgb(36, 210, 240, 228));
                _btnTopUpdatePill.Foreground = FreezeBrush(tone == UiSemanticTone.Success ? ColEmeraldPale : ColPlat2);
            }
        }

        // =========================================================================
        // Reusable WPF Direction H Obsidian Control Builders
        // =========================================================================
        private Border CreateObsidianGlassCard(double radius, Thickness padding) {
            var outer = new Border {
                CornerRadius = new CornerRadius(radius),
                BorderBrush = FreezeBrush(Color.FromArgb(38, 210, 240, 228)),
                BorderThickness = new Thickness(1),
                Background = CreateLinearBrush(Color.FromArgb(166, 20, 32, 27), Color.FromArgb(196, 8, 13, 11), 160),
                ClipToBounds = true,
                Effect = new DropShadowEffect { Color = Colors.Black, BlurRadius = 36, ShadowDepth = 12, Opacity = 0.56 }
            };

            var host = new Grid();
            // Subtle cursor-tracked specular sheen overlay
            var sheenBrush = new RadialGradientBrush {
                RadiusX = 0.32,
                RadiusY = 0.60,
                Center = new Point(-1, -1),
                GradientOrigin = new Point(-1, -1)
            };
            sheenBrush.GradientStops.Add(new GradientStop(Color.FromArgb(30, 184, 245, 220), 0.0));
            sheenBrush.GradientStops.Add(new GradientStop(Color.FromArgb(0, 184, 245, 220), 1.0));
            var sheenRect = new Rectangle { Fill = sheenBrush, IsHitTestVisible = false, Opacity = 0.0 };
            host.Children.Add(sheenRect);

            // Top 1px inner specular highlight rim with faded edges (signature iOS glass detail, zero corner overhang)
            var specGrad = new LinearGradientBrush { StartPoint = new Point(0, 0), EndPoint = new Point(1, 0) };
            specGrad.GradientStops.Add(new GradientStop(Color.FromArgb(0, 235, 255, 246), 0.0));
            specGrad.GradientStops.Add(new GradientStop(Color.FromArgb(76, 235, 255, 246), 0.14));
            specGrad.GradientStops.Add(new GradientStop(Color.FromArgb(76, 235, 255, 246), 0.86));
            specGrad.GradientStops.Add(new GradientStop(Color.FromArgb(0, 235, 255, 246), 1.0));
            specGrad.Freeze();
            var topSpec = new Border {
                Height = 1,
                VerticalAlignment = VerticalAlignment.Top,
                Margin = new Thickness(radius * 0.6, 0, radius * 0.6, 0),
                Background = specGrad,
                IsHitTestVisible = false
            };
            host.Children.Add(topSpec);

            var contentSlot = new ContentPresenter { Margin = padding };
            host.Children.Add(contentSlot);
            outer.Child = host;
            outer.Tag = contentSlot;

            outer.MouseMove += delegate(object s, MouseEventArgs e) {
                if (outer.ActualWidth <= 1 || outer.ActualHeight <= 1) return;
                Point pt = e.GetPosition(outer);
                Point rel = new Point(pt.X / outer.ActualWidth, pt.Y / outer.ActualHeight);
                sheenBrush.Center = rel;
                sheenBrush.GradientOrigin = rel;
                sheenRect.Opacity = 1.0;
            };
            outer.MouseLeave += delegate { sheenRect.Opacity = 0.0; };
            return outer;
        }

        private static void SetGlassCardContent(Border card, UIElement content) {
            var cp = card.Tag as ContentPresenter;
            if (cp != null) cp.Content = content;
        }

        private static FrameworkElement CreateTrackedTitaniumWordmark(string text, double fontSize, double trackingPx) {
            var sp = new StackPanel { Orientation = Orientation.Horizontal, HorizontalAlignment = HorizontalAlignment.Center };
            var brush = new LinearGradientBrush { StartPoint = new Point(0, 0), EndPoint = new Point(0, 1) };
            brush.GradientStops.Add(new GradientStop(Colors.White, 0.0));
            brush.GradientStops.Add(new GradientStop(Color.FromRgb(217, 229, 223), 0.52));
            brush.GradientStops.Add(new GradientStop(Color.FromRgb(124, 146, 137), 1.0));
            brush.Freeze();

            var shadow = new DropShadowEffect { Color = Colors.Black, BlurRadius = 24, ShadowDepth = 8, Opacity = 0.85 };
            for (int i = 0; i < text.Length; i++) {
                var tb = new TextBlock {
                    Text = text[i].ToString(),
                    FontFamily = FontDisp,
                    FontSize = fontSize,
                    FontWeight = FontWeights.Bold,
                    Foreground = brush,
                    Effect = shadow,
                    Margin = new Thickness(i == 0 ? 0 : trackingPx * 0.5, 0, i == text.Length - 1 ? 0 : trackingPx * 0.5, 0)
                };
                sp.Children.Add(tb);
            }
            return sp;
        }

        private static LinearGradientBrush CreateLinearBrush(Color c1, Color c2, double angleDeg) {
            var b = new LinearGradientBrush(c1, c2, angleDeg);
            b.Freeze();
            return b;
        }

        private static LinearGradientBrush CreateFadeHairline() {
            var b = new LinearGradientBrush { StartPoint = new Point(0, 0), EndPoint = new Point(1, 0) };
            b.GradientStops.Add(new GradientStop(Color.FromArgb(38, 210, 240, 228), 0.0));
            b.GradientStops.Add(new GradientStop(Color.FromArgb(10, 210, 240, 228), 1.0));
            b.Freeze();
            return b;
        }

        private static TextBlock CreateKickerText(string text, double bottomMargin = 9) {
            return new TextBlock {
                Text = text,
                FontFamily = FontMono,
                FontSize = 10.5,
                Foreground = FreezeBrush(Color.FromArgb(152, 184, 245, 220)),
                Margin = new Thickness(0, 0, 0, bottomMargin)
            };
        }

        private static TextBlock CreateTelText(string text) {
            return new TextBlock {
                Text = text,
                FontSize = 11.5,
                Foreground = FreezeBrush(ColPlat1),
                VerticalAlignment = VerticalAlignment.Center
            };
        }

        private static Border CreateTelDivider() {
            return new Border {
                Width = 1,
                Height = 11,
                Background = FreezeBrush(Color.FromArgb(44, 210, 240, 228)),
                Margin = new Thickness(11, 0, 11, 0),
                VerticalAlignment = VerticalAlignment.Center
            };
        }

        private static TextBlock CreateInlineLogLine() {
            return new TextBlock {
                Text = "",
                FontFamily = FontMono,
                FontSize = 11,
                Foreground = FreezeBrush(Color.FromArgb(222, 220, 235, 228)),
                TextTrimming = TextTrimming.CharacterEllipsis,
                Margin = new Thickness(0, 1, 0, 1)
            };
        }

        private static Border CreateObsidianInputContainer(string tagText, out TextBox box) {
            TextBlock dummy;
            return CreateObsidianInputContainer(tagText, out box, out dummy);
        }

        private static Border CreateObsidianInputContainer(string tagText, out TextBox box, out TextBlock badgeLabel) {
            var wrap = new Border {
                Height = 33,
                CornerRadius = new CornerRadius(9),
                Background = FreezeBrush(Color.FromArgb(156, 3, 6, 5)),
                BorderBrush = FreezeBrush(Color.FromArgb(38, 210, 240, 228)),
                BorderThickness = new Thickness(1),
                Padding = new Thickness(10, 0, 10, 0)
            };
            var dock = new DockPanel { LastChildFill = true };
            badgeLabel = new TextBlock {
                Text = tagText,
                FontSize = 10,
                Foreground = FreezeBrush(Color.FromArgb(205, 184, 245, 220)),
                VerticalAlignment = VerticalAlignment.Center,
                Margin = new Thickness(8, 0, 0, 0)
            };
            DockPanel.SetDock(badgeLabel, Dock.Right);
            dock.Children.Add(badgeLabel);

            box = new TextBox {
                FontFamily = FontMono,
                FontSize = 11.5,
                Foreground = FreezeBrush(ColPlat1),
                Background = Brushes.Transparent,
                BorderThickness = new Thickness(0),
                CaretBrush = FreezeBrush(ColEmeraldBright),
                SelectionBrush = FreezeBrush(Color.FromArgb(120, 20, 140, 94)),
                VerticalContentAlignment = VerticalAlignment.Center
            };
            dock.Children.Add(box);
            wrap.Child = dock;
            return wrap;
        }

        private static Border CreateHardwareRow(string keyLabel, string initInfo, out TextBlock lblTitle, out TextBlock lblSub, out TextBlock lblBadge, bool bottomLine) {
            var row = new Border {
                BorderBrush = FreezeBrush(Color.FromArgb(bottomLine ? (byte)24 : (byte)0, 210, 240, 228)),
                BorderThickness = new Thickness(0, 0, 0, bottomLine ? 1 : 0),
                Padding = new Thickness(0, 9, 0, 9)
            };
            var grid = new Grid();
            grid.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(54) });
            grid.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
            grid.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });

            var k = new TextBlock {
                Text = keyLabel,
                FontSize = 11,
                Foreground = FreezeBrush(ColPlat3),
                Margin = new Thickness(0, 2, 0, 0)
            };
            Grid.SetColumn(k, 0);
            grid.Children.Add(k);

            var body = new StackPanel { Margin = new Thickness(4, 0, 8, 0) };
            lblTitle = new TextBlock {
                Text = "检测中…",
                FontSize = 12,
                FontWeight = FontWeights.SemiBold,
                Foreground = FreezeBrush(ColPlat1),
                TextTrimming = TextTrimming.CharacterEllipsis
            };
            lblSub = new TextBlock {
                Text = initInfo,
                FontSize = 10.5,
                Foreground = FreezeBrush(ColPlat2),
                TextWrapping = TextWrapping.Wrap,
                Margin = new Thickness(0, 2, 0, 0)
            };
            body.Children.Add(lblTitle);
            body.Children.Add(lblSub);
            Grid.SetColumn(body, 1);
            grid.Children.Add(body);

            lblBadge = new TextBlock {
                Text = "…",
                FontSize = 10.5,
                FontWeight = FontWeights.Bold,
                Foreground = FreezeBrush(ColPlat2),
                Margin = new Thickness(0, 2, 0, 0)
            };
            Grid.SetColumn(lblBadge, 2);
            grid.Children.Add(lblBadge);

            row.Child = grid;
            return row;
        }

        private static Border CreateReqRow(string key, string val) {
            var b = new Border {
                BorderBrush = FreezeBrush(Color.FromArgb(20, 210, 240, 228)),
                BorderThickness = new Thickness(0, 0, 0, 1),
                Padding = new Thickness(0, 6, 0, 6)
            };
            var g = new Grid();
            g.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(68) });
            g.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
            var tk = new TextBlock { Text = key, FontSize = 11.5, FontWeight = FontWeights.SemiBold, Foreground = FreezeBrush(ColPlat1) };
            var tv = new TextBlock { Text = val, FontSize = 11.5, Foreground = FreezeBrush(ColPlat2), TextWrapping = TextWrapping.Wrap };
            Grid.SetColumn(tk, 0);
            Grid.SetColumn(tv, 1);
            g.Children.Add(tk);
            g.Children.Add(tv);
            b.Child = g;
            return b;
        }

        private static Border CreateKeycapRow(string[] keys, string desc) {
            var b = new Border {
                BorderBrush = FreezeBrush(Color.FromArgb(20, 210, 240, 228)),
                BorderThickness = new Thickness(0, 0, 0, 1),
                Padding = new Thickness(0, 5, 0, 5)
            };
            var dock = new DockPanel();
            var d = new TextBlock {
                Text = desc,
                FontSize = 11.5,
                Foreground = FreezeBrush(ColPlat2),
                VerticalAlignment = VerticalAlignment.Center
            };
            DockPanel.SetDock(d, Dock.Right);
            dock.Children.Add(d);

            var kp = new StackPanel { Orientation = Orientation.Horizontal, VerticalAlignment = VerticalAlignment.Center };
            for (int i = 0; i < keys.Length; i++) {
                var cap = new Border {
                    CornerRadius = new CornerRadius(5),
                    Padding = new Thickness(6, 2, 6, 2),
                    Margin = new Thickness(0, 0, 4, 0),
                    Background = FreezeBrush(Color.FromArgb(24, 255, 255, 255)),
                    BorderBrush = FreezeBrush(Color.FromArgb(52, 210, 240, 228)),
                    BorderThickness = new Thickness(1)
                };
                cap.Child = new TextBlock {
                    Text = keys[i],
                    FontFamily = FontMono,
                    FontSize = 10.5,
                    FontWeight = FontWeights.Bold,
                    Foreground = FreezeBrush(ColPlat1)
                };
                kp.Children.Add(cap);
            }
            dock.Children.Add(kp);
            b.Child = dock;
            return b;
        }

        private static ControlTemplate CreateRoundedButtonTemplate(double radius) {
            var tmpl = new ControlTemplate(typeof(Button));
            var border = new FrameworkElementFactory(typeof(Border));
            border.Name = "bd";
            border.SetValue(Border.CornerRadiusProperty, new CornerRadius(radius));
            border.SetBinding(Border.BackgroundProperty, new System.Windows.Data.Binding("Background") { RelativeSource = System.Windows.Data.RelativeSource.TemplatedParent });
            border.SetBinding(Border.BorderBrushProperty, new System.Windows.Data.Binding("BorderBrush") { RelativeSource = System.Windows.Data.RelativeSource.TemplatedParent });
            border.SetBinding(Border.BorderThicknessProperty, new System.Windows.Data.Binding("BorderThickness") { RelativeSource = System.Windows.Data.RelativeSource.TemplatedParent });
            border.SetBinding(Border.PaddingProperty, new System.Windows.Data.Binding("Padding") { RelativeSource = System.Windows.Data.RelativeSource.TemplatedParent });

            var cp = new FrameworkElementFactory(typeof(ContentPresenter));
            cp.SetValue(ContentPresenter.HorizontalAlignmentProperty, HorizontalAlignment.Center);
            cp.SetValue(ContentPresenter.VerticalAlignmentProperty, VerticalAlignment.Center);
            border.AppendChild(cp);
            tmpl.VisualTree = border;

            var hoverTrig = new Trigger { Property = UIElement.IsMouseOverProperty, Value = true };
            hoverTrig.Setters.Add(new Setter(UIElement.OpacityProperty, 0.92, "bd"));
            tmpl.Triggers.Add(hoverTrig);

            var pressTrig = new Trigger { Property = ButtonBase.IsPressedProperty, Value = true };
            pressTrig.Setters.Add(new Setter(UIElement.OpacityProperty, 0.78, "bd"));
            tmpl.Triggers.Add(pressTrig);

            var disTrig = new Trigger { Property = UIElement.IsEnabledProperty, Value = false };
            disTrig.Setters.Add(new Setter(UIElement.OpacityProperty, 0.58, "bd"));
            tmpl.Triggers.Add(disTrig);

            return tmpl;
        }

        private static Button CreateSegButton(object content, bool active) {
            var b = new Button {
                Content = content,
                Height = 24,
                Padding = new Thickness(15, 0, 15, 0),
                FontSize = 11.5,
                FontWeight = FontWeights.SemiBold,
                BorderThickness = new Thickness(1),
                Cursor = Cursors.Hand,
                Template = CreateRoundedButtonTemplate(12)
            };
            StyleSegButton(b, active);
            return b;
        }

        private static void StyleSegButton(Button b, bool active) {
            if (b == null) return;
            if (active) {
                b.Background = CreateLinearBrush(Color.FromArgb(48, 220, 245, 235), Color.FromArgb(20, 220, 245, 235), 90);
                b.BorderBrush = FreezeBrush(Color.FromArgb(66, 220, 245, 235));
                b.Foreground = FreezeBrush(Colors.White);
            } else {
                b.Background = Brushes.Transparent;
                b.BorderBrush = Brushes.Transparent;
                b.Foreground = FreezeBrush(ColPlat2);
            }
        }

        private static Button CreateGhostPillButton(string text, double height, double fontSize) {
            return new Button {
                Content = text,
                Height = height,
                Padding = new Thickness(12, 0, 12, 0),
                FontSize = fontSize,
                FontWeight = FontWeights.SemiBold,
                Foreground = FreezeBrush(ColPlat2),
                Background = FreezeBrush(Color.FromArgb(148, 14, 22, 18)),
                BorderBrush = FreezeBrush(Color.FromArgb(38, 210, 240, 228)),
                BorderThickness = new Thickness(1),
                Cursor = Cursors.Hand,
                Template = CreateRoundedButtonTemplate(height * 0.5)
            };
        }

        private static Button CreateCircularWinButton(string glyph, bool isClose) {
            var b = new Button {
                Content = glyph,
                Width = 26,
                Height = 26,
                FontSize = 10.5,
                Foreground = FreezeBrush(ColPlat2),
                Background = FreezeBrush(Color.FromArgb(14, 255, 255, 255)),
                BorderBrush = FreezeBrush(Color.FromArgb(26, 255, 255, 255)),
                BorderThickness = new Thickness(1),
                Cursor = Cursors.Hand,
                Template = CreateRoundedButtonTemplate(13)
            };
            if (isClose) {
                b.MouseEnter += delegate { b.Background = FreezeBrush(Color.FromArgb(180, 185, 28, 28)); b.Foreground = FreezeBrush(Colors.White); };
                b.MouseLeave += delegate { b.Background = FreezeBrush(Color.FromArgb(14, 255, 255, 255)); b.Foreground = FreezeBrush(ColPlat2); };
            }
            return b;
        }

        private static Button CreateObsidianRectButton(string text, double height, double hPad) {
            return new Button {
                Content = text,
                Height = height,
                Padding = new Thickness(hPad, 0, hPad, 0),
                FontSize = 11.5,
                FontWeight = FontWeights.SemiBold,
                Foreground = FreezeBrush(ColPlat1),
                Background = FreezeBrush(Color.FromArgb(20, 255, 255, 255)),
                BorderBrush = FreezeBrush(Color.FromArgb(46, 210, 240, 228)),
                BorderThickness = new Thickness(1),
                Cursor = Cursors.Hand,
                Template = CreateRoundedButtonTemplate(9)
            };
        }

        private static Button CreatePrimaryCtaButton(string text, bool glow) {
            var b = new Button {
                Content = text,
                Height = 40,
                Padding = new Thickness(28, 0, 28, 0),
                FontSize = 13.5,
                FontWeight = FontWeights.Bold,
                Foreground = FreezeBrush(Color.FromRgb(242, 255, 249)),
                Background = CreateLinearBrush(Color.FromRgb(26, 110, 78), Color.FromRgb(12, 59, 41), 90),
                BorderBrush = FreezeBrush(Color.FromArgb(120, 130, 245, 198)),
                BorderThickness = new Thickness(1),
                Cursor = Cursors.Hand,
                Template = CreateRoundedButtonTemplate(20)
            };
            if (glow) {
                b.Effect = new DropShadowEffect { Color = Color.FromRgb(16, 120, 80), BlurRadius = 22, ShadowDepth = 4, Opacity = 0.55 };
            }
            return b;
        }

        private static Button CreateSecondaryCtaButton(string text) {
            return new Button {
                Content = text,
                Height = 40,
                Padding = new Thickness(22, 0, 22, 0),
                FontSize = 13,
                FontWeight = FontWeights.SemiBold,
                Foreground = FreezeBrush(Color.FromArgb(95, 210, 240, 228)),
                Background = FreezeBrush(Color.FromArgb(12, 255, 255, 255)),
                BorderBrush = FreezeBrush(Color.FromArgb(36, 210, 240, 228)),
                BorderThickness = new Thickness(1),
                Cursor = Cursors.Hand,
                Template = CreateRoundedButtonTemplate(20)
            };
        }

        private static void ApplyButtonPalette(Button b, Brush bg, Brush border, Brush fg, bool glow) {
            if (b == null) return;
            b.Background = bg;
            b.BorderBrush = border;
            b.Foreground = fg;
            b.Effect = glow
                ? new DropShadowEffect { Color = Color.FromRgb(20, 140, 94), BlurRadius = 22, ShadowDepth = 4, Opacity = 0.45 }
                : null;
        }

        private static CheckBox CreateIosToggleSwitch(bool initialChecked) {
            var tmpl = new ControlTemplate(typeof(CheckBox));
            var track = new FrameworkElementFactory(typeof(Border));
            track.Name = "trk";
            track.SetValue(Border.WidthProperty, 38.0);
            track.SetValue(Border.HeightProperty, 20.0);
            track.SetValue(Border.CornerRadiusProperty, new CornerRadius(10));
            track.SetValue(Border.BackgroundProperty, FreezeBrush(Color.FromArgb(36, 255, 255, 255)));
            track.SetValue(Border.BorderBrushProperty, FreezeBrush(Color.FromArgb(44, 210, 240, 228)));
            track.SetValue(Border.BorderThicknessProperty, new Thickness(1));

            var thumb = new FrameworkElementFactory(typeof(Border));
            thumb.Name = "th";
            thumb.SetValue(Border.WidthProperty, 14.0);
            thumb.SetValue(Border.HeightProperty, 14.0);
            thumb.SetValue(Border.CornerRadiusProperty, new CornerRadius(7));
            thumb.SetValue(Border.BackgroundProperty, FreezeBrush(Color.FromRgb(232, 240, 236)));
            thumb.SetValue(FrameworkElement.HorizontalAlignmentProperty, HorizontalAlignment.Left);
            thumb.SetValue(FrameworkElement.VerticalAlignmentProperty, VerticalAlignment.Center);
            thumb.SetValue(FrameworkElement.MarginProperty, new Thickness(2, 0, 0, 0));
            track.AppendChild(thumb);
            tmpl.VisualTree = track;

            var chkTrig = new Trigger { Property = ToggleButton.IsCheckedProperty, Value = true };
            chkTrig.Setters.Add(new Setter(Border.BackgroundProperty, FreezeBrush(ColEmeraldMid), "trk"));
            chkTrig.Setters.Add(new Setter(Border.BorderBrushProperty, FreezeBrush(Color.FromArgb(145, 44, 230, 155)), "trk"));
            chkTrig.Setters.Add(new Setter(FrameworkElement.MarginProperty, new Thickness(20, 0, 0, 0), "th"));
            tmpl.Triggers.Add(chkTrig);

            return new CheckBox {
                IsChecked = initialChecked,
                Cursor = Cursors.Hand,
                VerticalAlignment = VerticalAlignment.Center,
                Template = tmpl
            };
        }

        private static Slider CreateEmeraldSlider(double min, double max, double val) {
            var sld = new Slider {
                Minimum = min,
                Maximum = max,
                Value = val,
                SmallChange = 0.01,
                LargeChange = 0.05,
                TickFrequency = 0.01,
                IsSnapToTickEnabled = true,
                Height = 20,
                VerticalAlignment = VerticalAlignment.Center,
                Cursor = Cursors.Hand
            };

            const string xaml =
                "<ControlTemplate xmlns='http://schemas.microsoft.com/winfx/2006/xaml/presentation' TargetType='Slider'>" +
                "  <Grid VerticalAlignment='Center'>" +
                "    <Border Height='4' CornerRadius='2' Background='#2E D2F0E4' VerticalAlignment='Center'/>" +
                "    <Track x:Name='PART_Track' xmlns:x='http://schemas.microsoft.com/winfx/2006/xaml'>" +
                "      <Track.DecreaseRepeatButton>" +
                "        <RepeatButton Command='Slider.DecreaseLarge' Focusable='False'>" +
                "          <RepeatButton.Template>" +
                "            <ControlTemplate TargetType='RepeatButton'>" +
                "              <Border Height='4' CornerRadius='2' VerticalAlignment='Center'>" +
                "                <Border.Background>" +
                "                  <LinearGradientBrush StartPoint='0,0' EndPoint='1,0'>" +
                "                    <GradientStop Color='#148C5E' Offset='0'/>" +
                "                    <GradientStop Color='#2CE69B' Offset='1'/>" +
                "                  </LinearGradientBrush>" +
                "                </Border.Background>" +
                "              </Border>" +
                "            </ControlTemplate>" +
                "          </RepeatButton.Template>" +
                "        </RepeatButton>" +
                "      </Track.DecreaseRepeatButton>" +
                "      <Track.IncreaseRepeatButton>" +
                "        <RepeatButton Command='Slider.IncreaseLarge' Focusable='False'>" +
                "          <RepeatButton.Template>" +
                "            <ControlTemplate TargetType='RepeatButton'>" +
                "              <Border Height='4' Background='Transparent'/>" +
                "            </ControlTemplate>" +
                "          </RepeatButton.Template>" +
                "        </RepeatButton>" +
                "      </Track.IncreaseRepeatButton>" +
                "      <Track.Thumb>" +
                "        <Thumb Width='14' Height='14' Focusable='False'>" +
                "          <Thumb.Template>" +
                "            <ControlTemplate TargetType='Thumb'>" +
                "              <Border Width='14' Height='14' CornerRadius='7' Background='#EDF3F0' BorderBrush='#2CE69B' BorderThickness='2'/>" +
                "            </ControlTemplate>" +
                "          </Thumb.Template>" +
                "        </Thumb>" +
                "      </Track.Thumb>" +
                "    </Track>" +
                "  </Grid>" +
                "</ControlTemplate>";
            sld.Template = (ControlTemplate)System.Windows.Markup.XamlReader.Parse(xaml.Replace("#2E D2F0E4", "#2ED2F0E4"));
            return sld;
        }

        private static void ApplyDarkScrollBarResources(FrameworkElement target) {
            try {
                const string sbXaml =
                    "<Style xmlns='http://schemas.microsoft.com/winfx/2006/xaml/presentation' xmlns:x='http://schemas.microsoft.com/winfx/2006/xaml' TargetType='ScrollBar'>" +
                    "  <Setter Property='Background' Value='Transparent'/>" +
                    "  <Setter Property='Width' Value='8'/>" +
                    "  <Setter Property='Template'>" +
                    "    <Setter.Value>" +
                    "      <ControlTemplate TargetType='ScrollBar'>" +
                    "        <Grid Background='Transparent'>" +
                    "          <Track x:Name='PART_Track' IsDirectionReversed='True'>" +
                    "            <Track.Thumb>" +
                    "              <Thumb>" +
                    "                <Thumb.Template>" +
                    "                  <ControlTemplate TargetType='Thumb'>" +
                    "                    <Border CornerRadius='4' Margin='1,2,1,2' Background='#3AD2F0E4'/>" +
                    "                  </ControlTemplate>" +
                    "                </Thumb.Template>" +
                    "              </Thumb>" +
                    "            </Track.Thumb>" +
                    "          </Track>" +
                    "        </Grid>" +
                    "      </ControlTemplate>" +
                    "    </Setter.Value>" +
                    "  </Setter>" +
                    "</Style>";
                var style = (Style)System.Windows.Markup.XamlReader.Parse(sbXaml);
                target.Resources.Add(typeof(ScrollBar), style);
            } catch { }
        }

        private void SetCustomResVisible(bool visible) {
            Visibility v = visible ? Visibility.Visible : Visibility.Collapsed;
            if (_pnlCustomResWrap != null) _pnlCustomResWrap.Visibility = v;
            if (_txtCustomRes != null) _txtCustomRes.Visibility = v;
            if (_btnApplyCustomRes != null) _btnApplyCustomRes.Visibility = v;
        }

        private static ComboBox CreateObsidianComboBox() {
            var cmb = new ComboBox {
                Height = 32,
                FontSize = 12,
                Foreground = FreezeBrush(ColPlat1),
                Background = FreezeBrush(Color.FromArgb(164, 3, 6, 5)),
                BorderBrush = FreezeBrush(Color.FromArgb(42, 210, 240, 228)),
                BorderThickness = new Thickness(1),
                Cursor = Cursors.Hand
            };

            // Custom dark obsidian ComboBox template (zero Win32 white chrome!)
            var tmpl = new ControlTemplate(typeof(ComboBox));
            var root = new FrameworkElementFactory(typeof(Grid));

            var toggle = new FrameworkElementFactory(typeof(ToggleButton));
            toggle.Name = "ToggleButton";
            toggle.SetValue(ToggleButton.FocusableProperty, false);
            toggle.SetValue(ToggleButton.ClickModeProperty, ClickMode.Press);
            toggle.SetBinding(ToggleButton.IsCheckedProperty, new System.Windows.Data.Binding("IsDropDownOpen") {
                Mode = System.Windows.Data.BindingMode.TwoWay,
                RelativeSource = System.Windows.Data.RelativeSource.TemplatedParent
            });

            var tgTmpl = new ControlTemplate(typeof(ToggleButton));
            var tgBd = new FrameworkElementFactory(typeof(Border));
            tgBd.SetValue(Border.CornerRadiusProperty, new CornerRadius(9));
            tgBd.SetValue(Border.BackgroundProperty, FreezeBrush(Color.FromArgb(164, 3, 6, 5)));
            tgBd.SetValue(Border.BorderBrushProperty, FreezeBrush(Color.FromArgb(42, 210, 240, 228)));
            tgBd.SetValue(Border.BorderThicknessProperty, new Thickness(1));
            var arrow = new FrameworkElementFactory(typeof(TextBlock));
            arrow.SetValue(TextBlock.TextProperty, "▼");
            arrow.SetValue(TextBlock.FontSizeProperty, 9.5);
            arrow.SetValue(TextBlock.ForegroundProperty, FreezeBrush(ColPlat2));
            arrow.SetValue(FrameworkElement.HorizontalAlignmentProperty, HorizontalAlignment.Right);
            arrow.SetValue(FrameworkElement.VerticalAlignmentProperty, VerticalAlignment.Center);
            arrow.SetValue(FrameworkElement.MarginProperty, new Thickness(0, 0, 11, 0));
            tgBd.AppendChild(arrow);
            tgTmpl.VisualTree = tgBd;
            toggle.SetValue(Control.TemplateProperty, tgTmpl);
            root.AppendChild(toggle);

            var contentSite = new FrameworkElementFactory(typeof(ContentPresenter));
            contentSite.SetValue(UIElement.IsHitTestVisibleProperty, false);
            contentSite.SetValue(FrameworkElement.HorizontalAlignmentProperty, HorizontalAlignment.Left);
            contentSite.SetValue(FrameworkElement.VerticalAlignmentProperty, VerticalAlignment.Center);
            contentSite.SetValue(FrameworkElement.MarginProperty, new Thickness(11, 0, 26, 0));
            contentSite.SetBinding(ContentPresenter.ContentProperty, new System.Windows.Data.Binding("SelectionBoxItem") { RelativeSource = System.Windows.Data.RelativeSource.TemplatedParent });
            root.AppendChild(contentSite);

            var popup = new FrameworkElementFactory(typeof(Popup));
            popup.Name = "Popup";
            popup.SetValue(Popup.PlacementProperty, PlacementMode.Bottom);
            popup.SetValue(Popup.AllowsTransparencyProperty, true);
            popup.SetValue(Popup.FocusableProperty, false);
            popup.SetValue(Popup.PopupAnimationProperty, PopupAnimation.Fade);
            popup.SetBinding(Popup.IsOpenProperty, new System.Windows.Data.Binding("IsDropDownOpen") { RelativeSource = System.Windows.Data.RelativeSource.TemplatedParent });

            var dropBd = new FrameworkElementFactory(typeof(Border));
            dropBd.SetValue(Border.CornerRadiusProperty, new CornerRadius(10));
            dropBd.SetValue(Border.MarginProperty, new Thickness(0, 4, 0, 0));
            dropBd.SetValue(Border.PaddingProperty, new Thickness(4));
            dropBd.SetValue(Border.BackgroundProperty, FreezeBrush(Color.FromArgb(245, 9, 16, 13)));
            dropBd.SetValue(Border.BorderBrushProperty, FreezeBrush(Color.FromArgb(62, 210, 240, 228)));
            dropBd.SetValue(Border.BorderThicknessProperty, new Thickness(1));
            dropBd.SetBinding(FrameworkElement.MinWidthProperty, new System.Windows.Data.Binding("ActualWidth") { RelativeSource = System.Windows.Data.RelativeSource.TemplatedParent });

            var sv = new FrameworkElementFactory(typeof(ScrollViewer));
            var items = new FrameworkElementFactory(typeof(StackPanel));
            items.SetValue(Panel.IsItemsHostProperty, true);
            sv.AppendChild(items);
            dropBd.AppendChild(sv);
            popup.AppendChild(dropBd);
            root.AppendChild(popup);
            tmpl.VisualTree = root;
            cmb.Template = tmpl;

            // Dark obsidian ComboBoxItem style
            var itemStyle = new Style(typeof(ComboBoxItem));
            var itemTmpl = new ControlTemplate(typeof(ComboBoxItem));
            var ibd = new FrameworkElementFactory(typeof(Border));
            ibd.Name = "ibd";
            ibd.SetValue(Border.CornerRadiusProperty, new CornerRadius(6));
            ibd.SetValue(Border.PaddingProperty, new Thickness(9, 6, 9, 6));
            ibd.SetValue(Border.BackgroundProperty, Brushes.Transparent);
            var icp = new FrameworkElementFactory(typeof(ContentPresenter));
            ibd.AppendChild(icp);
            itemTmpl.VisualTree = ibd;

            var hi = new Trigger { Property = ComboBoxItem.IsHighlightedProperty, Value = true };
            hi.Setters.Add(new Setter(Border.BackgroundProperty, FreezeBrush(Color.FromArgb(44, 44, 230, 155)), "ibd"));
            itemTmpl.Triggers.Add(hi);

            var sel = new Trigger { Property = ComboBoxItem.IsSelectedProperty, Value = true };
            sel.Setters.Add(new Setter(Control.ForegroundProperty, FreezeBrush(ColEmeraldBright)));
            itemStyle.Triggers.Add(sel);

            itemStyle.Setters.Add(new Setter(Control.ForegroundProperty, FreezeBrush(ColPlat1)));
            itemStyle.Setters.Add(new Setter(Control.TemplateProperty, itemTmpl));
            cmb.ItemContainerStyle = itemStyle;

            return cmb;
        }

        // =========================================================================
        // Diagnostic Verification Capture & Demo State Injection (Default OFF)
        // =========================================================================
        internal void InjectDemoUiStateForVerification(string mode) {
            if (string.Equals(mode, "ready", StringComparison.OrdinalIgnoreCase)) {
                _hasActiveError = false;
                _activeErrorText = "";
                _pnlHomeError.Visibility = Visibility.Collapsed;
                _pnlConfigError.Visibility = Visibility.Collapsed;
                _adapter = new AdapterInfo { Ok = true, Name = "AMD Radeon RX 9070", VendorHex = "0x1002", DriverVersion = "26.12.1", Wave = 64, VramMb = 16384, Rebar = true };
                _cpu = new CpuInfo { Parsed = true, Ok = true, Brand = "AMD Ryzen 7 7800X3D", Vendor = "AuthenticAMD", Profile = "native-zen2", Sig = "zen2" };
                UpdateGpuLabel();
                UpdateCpuLabel();
                _lblRamTitle.Text = "32.0 GB（可用 21.4 GB）";
                _lblRamInfo.Text = "满足推荐要求（≥ 32 GB）";
                _lblRamBadge.Text = "推荐";
                _lblRamBadge.Foreground = FreezeBrush(ColEmeraldBright);
                _ramTone = UiSemanticTone.Success;
                _lblDiskTitle.Text = "目标盘 E:\\ [NVMe] · 642.8 GB";
                _lblDiskInfo.Text = "需预留 ≥ 320.0 GB — 空间充足";
                _lblDiskBadge.Text = "充足";
                _lblDiskBadge.Foreground = FreezeBrush(ColEmeraldBright);
                _diskTone = UiSemanticTone.Success;
                _updatingPaths = true;
                _txtSource.Text = @"D:\Games\Origin_1.0.2.1";
                _txtOutput.Text = @"E:\doomsday";
                _updatingPaths = false;
                _lblSourceStatus.Text = "✓ 已通过 88/88 项 1.0.2.1 预检（只读）";
                _lblSourceStatus.Foreground = FreezeBrush(ColEmeraldBright);
                _lblOutputStatus.Text = "✓ 独立转译目录 [NVMe]";
                _lblOutputStatus.Foreground = FreezeBrush(ColEmeraldBright);
                _lblOutputDriveBadge.Text = "NVMe";
                _lblUpdateStatus.Text = string.Format("已是最新（{0}）", _version);
                _lblUpdateStatus.Foreground = FreezeBrush(ColEmeraldBright);
                UpdateTopUpdatePillVisual("已是最新", UiSemanticTone.Success, false);
                _sourceValid = true;
                _outputValid = true;
                _diskOk = true;
                _busy = false;
                SetConvertingVisualMode(false);
                _lblHomeEyebrow.Text = "LOCAL NATIVE BUILD · 88/88 VERIFIED · 4/4 HARDWARE READY";
                _lblTiming.Text = "已用 --:-- · 剩余 --:--";
                _lblDockMeta.Text = "原件只读 · 绝不触碰 290 GB 转译目录";
                _btnConvert.Content = "开始转译";
                _btnConvert.IsEnabled = true;
                _btnPlay.Content = "开始游戏";
                _btnPlay.IsEnabled = false;
                StylePrimaryActionButtons(true, false, false, false);
                UpdateStepFilamentsUi(new double[TotalSteps + 1], null);
                UpdateEclipseProgressArc(0, false);
                RefreshHomeTelemetryStrip();
                _lblTelRam.Text = "32 GB RAM";
                _lblTelDisk.Text = @"E:\ NVMe 642.8 GB";
                SwitchTab(LauncherTab.Home, false);
            } else if (string.Equals(mode, "converting", StringComparison.OrdinalIgnoreCase)) {
                InjectDemoUiStateForVerification("ready");
                _busy = true;
                SetConvertingVisualMode(true);
                _lblHomeEyebrow.Text = "DAG PARALLEL PIPELINE · 3/8 COMPLETE · CHECKPOINT PROTECTED";
                _lblConvertingPct.Text = "62.4%";
                _lblStepStatus.Text = "DAG 并行转译中 · 第2步 (levels.rpf 68.6%) + 第4步 (levels.g6rg 44.2%)";
                _lblTiming.Text = "已用 08:42 · 剩余 约 05:18";
                _lblDockMeta.Text = "支持中途退出后断点续做";
                _btnConvert.Content = "正在转译 · 62.4%";
                _btnConvert.IsEnabled = false;
                _btnPlay.IsEnabled = false;
                StylePrimaryActionButtons(false, false, false, true);
                double[] prog = new double[] { 0, 1.0, 0.686, 1.0, 0.442, 1.0, 0.0, 0.0, 0.0 };
                string[] act = new string[] { null, null, "RPF9", null, "G6RG", null, null, null, null };
                _currentProgressPermille = 624;
                UpdateStepFilamentsUi(prog, act);
                UpdateEclipseProgressArc(624, true);
                _recentLogs.Clear();
                _recentLogs.Enqueue("[15:21:04] [STEP 1] 校验 88 项 1.0.2.1 原件 SHA-256 全部通过 (151.4 GB, 42.6s)");
                _recentLogs.Enqueue("[15:24:11] [DAG] 并行管线激活：第 2 步 (RPF9 融合转换) + 第 4 步 (G6RG 光追几何)");
                _recentLogs.Enqueue("[15:25:38] [RPF9] levels.rpf (5/7) — 31,420 / 45,800 MB (68.6%) · NVMe 1.65 GB/s");
                RefreshInlineLogPreview();
                SwitchTab(LauncherTab.Home, false);
            } else if (string.Equals(mode, "complete", StringComparison.OrdinalIgnoreCase)) {
                InjectDemoUiStateForVerification("ready");
                _lblHomeEyebrow.Text = "8/8 STAGES COMPLETE · PSO v6 WAVE64 READY";
                _lblTiming.Text = "8/8 全部就绪 · 上次耗时 14:06";
                _btnConvert.Content = "✓ 已完成转译";
                _btnConvert.IsEnabled = false;
                _btnPlay.Content = "▶ 开始游戏";
                _btnPlay.IsEnabled = true;
                StylePrimaryActionButtons(false, true, true, false);
                double[] done = new double[] { 0, 1, 1, 1, 1, 1, 1, 1, 1 };
                _currentProgressPermille = 1000;
                UpdateStepFilamentsUi(done, null);
                UpdateEclipseProgressArc(1000, true);
                _stagedVersionVisual = "c9d4a02";
                _lblUpdateStatus.Text = string.Format("更新就绪（{0} → c9d4a02），点“重启更新”生效", _version);
                _lblUpdateStatus.Foreground = FreezeBrush(ColEmeraldBright);
                _btnApplyUpdate.Visibility = Visibility.Visible;
                _btnApplyUpdate.IsEnabled = true;
                UpdateTopUpdatePillVisual(_lblUpdateStatus.Text, UiSemanticTone.Success, true);
                SwitchTab(LauncherTab.Home, false);
            } else if (string.Equals(mode, "config", StringComparison.OrdinalIgnoreCase)) {
                InjectDemoUiStateForVerification("ready");
                SwitchTab(LauncherTab.Config, false);
            } else if (string.Equals(mode, "log", StringComparison.OrdinalIgnoreCase)) {
                InjectDemoUiStateForVerification("converting");
                _recentLogs.Clear();
                _recentLogs.Enqueue(string.Format("[15:20:21] === doomsday 安装与启动器启动 (版本 {0}) ===", _version));
                _recentLogs.Enqueue("[15:20:22] [GPU] AMD Radeon RX 9070 | 驱动 26.12.1 | Wave64 | 16.0 GB | 增强屏障 OK");
                _recentLogs.Enqueue("[15:20:22] [CPU] AMD Ryzen 7 7800X3D | 执行文件：AMD 专用版 (native-zen2)");
                _recentLogs.Enqueue("[15:21:04] [STEP 1] SHA-256 校验 88/88 项 1.0.2.1 原件全部通过 (151.4 GB, 42.6s)");
                _recentLogs.Enqueue("[15:23:18] [STEP 3] TTPF 贴图库 57/57 包转换并校验通过");
                _recentLogs.Enqueue("[15:24:11] [DAG] 并行管线激活：第 2 步 (RPF9 融合转换) + 第 4 步 (G6RG 光追几何)");
                _recentLogs.Enqueue("[15:25:38] [RPF9] levels.rpf (5/7) — 已写入 31,420 / 45,800 MB (68.6%) · NVMe 1.65 GB/s");
                _recentLogs.Enqueue("[15:25:42] [G6RG] levels.g6rg (4/7) — BLAS 索引构建 44.2%");
                _lblLogFooterStatus.Text = "DAG 并行转译中 · 总进度 62.4% · 已用 08:42 · 预计剩余 约 05:18";
                SwitchTab(LauncherTab.Log, false);
            } else if (string.Equals(mode, "alert", StringComparison.OrdinalIgnoreCase)) {
                InjectDemoUiStateForVerification("ready");
                _adapter = new AdapterInfo { Ok = false, Name = "NVIDIA GeForce RTX 4080", VendorHex = "0x10de", DriverVersion = "555.85", Wave = 32, VramMb = 16384, Missing = "D3D12 增强屏障 (需显卡驱动支持)" };
                UpdateGpuLabel();
                _lblRamTitle.Text = "16.0 GB（可用 7.8 GB）";
                _lblRamInfo.Text = "满足 16 GB 最低要求（推荐 32 GB；游玩前建议关闭高内存后台）";
                _lblRamBadge.Text = "偏紧";
                _lblRamBadge.Foreground = FreezeBrush(ColWarn);
                _ramTone = UiSemanticTone.Warning;
                _lblDiskTitle.Text = "目标盘 D:\\ [SSD] · 仅 142.5 GB";
                _lblDiskInfo.Text = "不足所需的约 320.0 GB（还差 177.5 GB），请改选空间充足的硬盘！";
                _lblDiskBadge.Text = "不足";
                _lblDiskBadge.Foreground = FreezeBrush(ColErr);
                _diskTone = UiSemanticTone.Error;
                _updatingPaths = true;
                _txtOutput.Text = @"D:\Games\Origin_1.0.2.1\out";
                _updatingPaths = false;
                _lblOutputStatus.Text = "错误：游戏转译目录与原件目录重叠！切勿选在原件目录里";
                _lblOutputStatus.Foreground = FreezeBrush(ColErr);
                _lblOutputDriveBadge.Text = "目录重叠";
                _cmbDisplayMode.SelectedIndex = PresetDisplayModes.Length;
                SetCustomResVisible(true);
                _txtCustomRes.Text = "1921x1080";
                _lblDisplayHint.Text = "自定义分辨率无效（宽与高均须为偶数，例如 1920x1080），已保持为：auto";
                _lblDisplayHint.Foreground = FreezeBrush(ColErr);
                _btnConvert.IsEnabled = false;
                StylePrimaryActionButtons(false, false, false, false);
                ShowErrorImmediate("游戏转译目录与原件目录重叠！请选择独立目录；且当前显卡缺少 D3D12 增强屏障（请更新显卡驱动并确认系统为 Windows 10 2004+）。");
                RefreshHomeTelemetryStrip();
                _lblTelRam.Text = "16 GB RAM";
                _lblTelDisk.Text = @"D:\ SSD 142.5 GB";
                SwitchTab(LauncherTab.Config, false);
            }
        }

        internal void CaptureCurrentVisualToPng(string outPath) {
            Directory.CreateDirectory(System.IO.Path.GetDirectoryName(System.IO.Path.GetFullPath(outPath)));
            _rootGrid.Measure(new Size(WindowLogicalWidth, WindowLogicalHeight));
            _rootGrid.Arrange(new Rect(0, 0, WindowLogicalWidth, WindowLogicalHeight));
            _rootGrid.UpdateLayout();
            var rtb = new RenderTargetBitmap(WindowLogicalWidth, WindowLogicalHeight, 96, 96, PixelFormats.Pbgra32);
            rtb.Render(_rootGrid);
            var enc = new PngBitmapEncoder();
            enc.Frames.Add(BitmapFrame.Create(rtb));
            using (var fs = File.Create(outPath)) {
                enc.Save(fs);
            }
        }

        private void ShowErrorImmediate(string msg) {
            _hasActiveError = true;
            _activeErrorText = msg ?? "";
            string logHint = !string.IsNullOrEmpty(_launcherLogPath) ? _launcherLogPath : "转译目录\\build\\launcher.log";
            string full = "出错了：" + _activeErrorText + "\n详细日志位置：" + logHint + "，可点击“导出日志”发回排查。";
            if (_lblError != null) _lblError.Text = full;
            if (_pnlConfigError != null) _pnlConfigError.Visibility = Visibility.Visible;
            if (_lblHomeError != null) _lblHomeError.Text = "出错了：" + _activeErrorText;
            if (_pnlHomeError != null) _pnlHomeError.Visibility = Visibility.Visible;
            if (_navHomeDot != null) _navHomeDot.Fill = FreezeBrush(ColErr);
        }

        private void HideErrorImmediate() {
            _hasActiveError = false;
            _activeErrorText = "";
            if (_pnlConfigError != null) _pnlConfigError.Visibility = Visibility.Collapsed;
            if (_pnlHomeError != null) _pnlHomeError.Visibility = Visibility.Collapsed;
        }

        // Internal test hooks used strictly by LauncherRegressionTests.cs (never invoked in production)
        internal void SelectDisplayModeIndexForTest(int index) {
            if (_cmbDisplayMode != null && index >= 0 && index < _cmbDisplayMode.Items.Count) {
                _cmbDisplayMode.SelectedIndex = index;
            }
        }

        internal void ApplyCustomResTextForTest(string raw) {
            if (_txtCustomRes != null) _txtCustomRes.Text = raw ?? "";
            OnApplyCustomResClicked(this, EventArgs.Empty);
        }

        internal void SetMouseSensTextForTest(string raw) {
            if (_txtMouseSens != null) _txtMouseSens.Text = raw ?? "";
            OnMouseSensTextCommitted(this, EventArgs.Empty);
        }

        internal void SetInvertYForTest(bool invert) {
            if (_chkInvertY != null) _chkInvertY.IsChecked = invert;
        }

        internal void SetAutoUpdateForTest(bool enabled) {
            if (_chkAutoUpdate != null) _chkAutoUpdate.IsChecked = enabled;
        }

        internal string GetDisplayModeStateForTest() {
            return _displayMode ?? "";
        }

        internal string CollectAllUiVisibleTextForAudit() {
            var sb = new StringBuilder();
            sb.AppendLine(this.Title ?? "");
            CollectTextRecursive(_rootGrid, sb);
            return sb.ToString();
        }

        private static void CollectTextRecursive(DependencyObject node, StringBuilder sb) {
            if (node == null) return;
            var tb = node as TextBlock;
            if (tb != null && !string.IsNullOrEmpty(tb.Text)) sb.AppendLine(tb.Text);
            var btn = node as Button;
            if (btn != null && btn.Content is string) sb.AppendLine((string)btn.Content);
            var cmb = node as ComboBox;
            if (cmb != null) {
                foreach (object item in cmb.Items) {
                    if (item != null) sb.AppendLine(item.ToString());
                }
            }
            foreach (object child in LogicalTreeHelper.GetChildren(node)) {
                var dep = child as DependencyObject;
                if (dep != null) CollectTextRecursive(dep, sb);
            }
        }
    }
}
