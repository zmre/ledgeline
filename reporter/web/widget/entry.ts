// The widget bundle's entry: its styles (the themes' tokens, generated from
// packages/ui at build time, and its own rules), then the widget itself.
import "virtual:lr-themes.css";
import "./widget.css";
import {start} from "./main";

start(window);
