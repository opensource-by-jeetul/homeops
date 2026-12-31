import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useState, type FormEvent, type ReactNode } from "react";
import { api, type AuthState, type Principal } from "../lib/api";
import { Loading } from "../design-system";

export function useAuth() {
  return useQuery({ queryKey: ["auth"], queryFn: () => api<AuthState>("/auth/state"), staleTime: 60_000 });
}

/** Renders setup (first run), login, or the app. */
export function AuthGate({ children }: { children: (user: Principal) => ReactNode }) {
  const auth = useAuth();
  if (auth.isPending) return <div className="auth"><Loading rows={3} /></div>;
  if (auth.isError) return <div className="auth"><p role="alert">HomeOps API is unreachable.</p></div>;
  if (auth.data.user) return <>{children(auth.data.user)}</>;
  return <AuthForm setup={auth.data.setup_required} />;
}

function AuthForm({ setup }: { setup: boolean }) {
  const qc = useQueryClient();
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  async function submit(e: FormEvent<HTMLFormElement>) {
    e.preventDefault();
    const f = new FormData(e.currentTarget);
    setBusy(true);
    setError(null);
    try {
      await api(setup ? "/auth/setup" : "/auth/login", {
        method: "POST",
        body: JSON.stringify({ token: f.get("token"), username: f.get("username"), password: f.get("password") }),
      });
      await qc.invalidateQueries({ queryKey: ["auth"] });
    } catch (err) {
      setError(err instanceof Error ? err.message : "Failed");
    } finally {
      setBusy(false);
    }
  }

  return (
    <main className="auth">
      <form onSubmit={submit} aria-labelledby="auth-title">
        <div className="brand"><span className="brand-mark" aria-hidden />HomeOps</div>
        <h1 id="auth-title">{setup ? "Create the first administrator" : "Sign in"}</h1>
        {setup && (
          <p className="muted">
            Paste the one-time setup token printed in the HomeOps server log (<code>No users exist…</code>).
          </p>
        )}
        {setup && (
          <label className="field">Setup token<input className="input mono" name="token" required autoComplete="off" /></label>
        )}
        <label className="field">Username<input className="input" name="username" required autoComplete="username" /></label>
        <label className="field">
          Password{setup && <span className="faint"> (at least 12 characters)</span>}
          <input className="input" name="password" type="password" required minLength={setup ? 12 : 1} autoComplete={setup ? "new-password" : "current-password"} />
        </label>
        {error && <p role="alert" className="health-critical">{error}</p>}
        <button className="btn btn-primary" disabled={busy}>{setup ? "Create administrator" : "Sign in"}</button>
      </form>
    </main>
  );
}
