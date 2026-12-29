use eframe::egui;
use thinsrv::ui::serial_console::SerialConsoleWindow;

const LOREM_LINES: [&str; 25] = [
    "01 Lorem ipsum dolor sit amet, consectetur adipiscing elit.",
    "02 Sed do eiusmod tempor incididunt ut labore et dolore magna aliqua.",
    "03 Ut enim ad minim veniam, quis nostrud exercitation ullamco laboris.",
    "04 Nisi ut aliquip ex ea commodo consequat. Duis aute irure dolor in.",
    "05 Reprehenderit in voluptate velit esse cillum dolore eu fugiat nulla.",
    "06 Pariatur. Excepteur sint occaecat cupidatat non proident, sunt in.",
    "07 Culpa qui officia deserunt mollit anim id est laborum.",
    "08 Integer nec odio. Praesent libero. Sed cursus ante dapibus diam.",
    "09 Sed nisi. Nulla quis sem at nibh elementum imperdiet.",
    "10 Duis sagittis ipsum. Praesent mauris. Fusce nec tellus sed augue.",
    "11 Semper porta. Mauris massa. Vestibulum lacinia arcu eget nulla.",
    "12 Class aptent taciti sociosqu ad litora torquent per conubia nostra.",
    "13 Per inceptos himenaeos. Curabitur sodales ligula in libero.",
    "14 Sed dignissim lacinia nunc. Curabitur tortor. Pellentesque nibh.",
    "15 Aenean quam. In scelerisque sem at dolor. Maecenas mattis.",
    "16 Sed convallis tristique sem. Proin ut ligula vel nunc egestas porttitor.",
    "17 Morbi lectus risus, iaculis vel, suscipit quis, luctus non, massa.",
    "18 Fusce ac turpis quis ligula lacinia aliquet. Mauris ipsum.",
    "19 Nulla metus metus, ullamcorper vel, tincidunt sed, euismod in, nibh.",
    "20 Quisque volutpat condimentum velit. Class aptent taciti sociosqu.",
    "21 Ad litora torquent per conubia nostra, per inceptos himenaeos.",
    "22 Nam nec ante. Sed lacinia, urna non tincidunt mattis, tortor neque.",
    "23 Adipiscing diam, a cursus ipsum ante quis turpis. Nulla facilisi.",
    "24 Ut fringilla. Suspendisse potenti. Nunc feugiat mi a tellus consequat.",
    "25 Imperdiet. Vestibulum sapien. Proin quam. Etiam ultrices.",
];

struct ConsoleDemoApp {
    console: SerialConsoleWindow,
    open: bool,
}

impl ConsoleDemoApp {
    fn new() -> Self {
        let mut console = SerialConsoleWindow::new("80x25 Serial Console Demo", 1);
        console.on_console_attach(true);

        // Home cursor and write 25 lines of Lorem Ipsum into the 80x25 buffer.
        console.on_console_rx(b"\x1b[H");
        for (i, line) in LOREM_LINES.iter().enumerate() {
            let trimmed: String = line.chars().take(80).collect();
            if i + 1 < LOREM_LINES.len() {
                let payload = format!("{trimmed}\r\n");
                console.on_console_rx(payload.as_bytes());
            } else {
                console.on_console_rx(trimmed.as_bytes());
            }
        }

        Self {
            console,
            open: true,
        }
    }
}

impl eframe::App for ConsoleDemoApp {
    fn ui(&mut self, root_ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = root_ui.ctx().clone();
        if !self.open {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }

        egui::CentralPanel::default().show(root_ui, |ui| {
            ui.label("80x25 ANSI Serial Console Demo — use + / - on the window bar to scale text.");
        });

        self.console.show_window(&ctx, &mut self.open);
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    eframe::run_native(
        "80x25 Serial Console Demo",
        eframe::NativeOptions::default(),
        Box::new(|_cc| Ok(Box::new(ConsoleDemoApp::new()))),
    )
    .map_err(|e| format!("eframe error: {e}").into())
}