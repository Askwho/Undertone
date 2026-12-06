import "@fontsource-variable/figtree";
import "@fontsource-variable/newsreader/opsz.css";
import "./lib/theme.css";
import { mount } from "svelte";
import Overlay from "./Overlay.svelte";

export default mount(Overlay, { target: document.getElementById("app")! });
