import { useQueryClient } from "@tanstack/react-query";
import { useEffect, useState } from "react";
import { NavLink, Outlet } from "react-router";
import { api, type Principal } from "../lib/api";
import { useLiveUpdates } from "../lib/live";

type Theme = "system" | "light" | "dark";

function useTheme(): [Theme, (t: Theme) => void] {
  const [theme, setTheme] = useState<Theme>(() => (localStorage.getItem("homeops.theme") as Theme) ?? "system");
  useEffect(() => {
    if (theme === "system") document.documentElement.removeAttribute("data-theme");
    else document.documentElement.setAttribute("data-theme", theme);
    localStorage.setItem("homeops.theme", theme);
  }, [theme]);
  return [theme, setTheme];
}

/** Sections appear only when their phase ships: no placeholder screens. */
export function Shell({ user }: { user: Principal }) {
  const [theme, setTheme] = useTheme();
  const live = useLiveUpdates();
  const qc = useQueryClient();
  const isAdmin = user.type === "user" && user.role === "admin";

  async function logout() {
    await api("/auth/logout", { method: "POST" });
    qc.clear();
    await qc.invalidateQueries({ queryKey: ["auth"] });
  }

  return (
    <div className="shell">
      <nav className="rail" aria-label="Main navigation">
        <div className="brand"><span className="brand-mark" aria-hidden />HomeOps</div>
        <NavLink to="/" end>Overview</NavLink>
        <div className="rail-section">Explore</div>
        <NavLink to="/inventory">Inventory</NavLink>
        <NavLink to="/topology">Topology</NavLink>
        <NavLink to="/changes">Changes</NavLink>
        <NavLink to="/discovery">Discovery</NavLink>
        {isAdmin && (
          <>
            <div className="rail-section">Integrations</div>
            <NavLink to="/integrations">MCP &amp; tokens</NavLink>
            <NavLink to="/audit">Audit log</NavLink>
          </>
        )}
        <div className="rail-foot">
          <span className={`live live-${live}`} role="status" title="Inventory updates stream from the server as the cluster changes">
            {live === "live" ? "Live" : live === "connecting" ? "Reconnecting…" : "Updates paused"}
          </span>
          <span>{user.type === "user" ? `${user.username} · ${user.role}` : user.name}</span>
          <label className="field">
            Theme
            <select value={theme} onChange={(e) => setTheme(e.target.value as Theme)}>
              <option value="system">System</option>
              <option value="light">Light</option>
              <option value="dark">Dark</option>
            </select>
          </label>
          <button className="btn btn-quiet" onClick={logout} style={{ alignSelf: "flex-start", paddingLeft: 0 }}>
            Sign out
          </button>
        </div>
      </nav>
      <main className="main" id="main">
        <Outlet />
      </main>
    </div>
  );
}
