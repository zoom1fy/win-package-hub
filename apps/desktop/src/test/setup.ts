import "@testing-library/jest-dom/vitest";
import { cleanup } from "@testing-library/react";
import { afterEach } from "vitest";
import { resetThemeForTests } from "../lib/theme";
import { resetJobsStore } from "../stores/jobs";
import { resetSessionStore } from "../stores/session";
import { resetUiStore } from "../stores/ui";

afterEach(() => {
  cleanup();
  resetSessionStore();
  resetJobsStore();
  resetUiStore();
  resetThemeForTests();
  document.documentElement.removeAttribute("data-theme");
  document.documentElement.style.colorScheme = "";
});
