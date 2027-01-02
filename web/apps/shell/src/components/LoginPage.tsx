import { useState, type FormEvent } from "react";
import { useTranslation } from "react-i18next";
import { useNavigate } from "react-router-dom";
import { Fingerprint } from "lucide-react";
import { Button, Card, CardBody, CardHeader } from "@nastra/ui";
import { DesktopWallpaper } from "./DesktopWallpaper";
import {
  ApiError,
  apiErrorText,
  authenticateWithPasskey,
  useApiClient,
  webAuthnSecureContext,
  webAuthnSupported,
  type LoginRequest,
  type LoginResponse,
} from "@nastra/api";

function loginErrorMessage(error: unknown, t: (key: string) => string): string {
  if (error instanceof ApiError) {
    if (error.code === "UNAUTHORIZED") return t("login.error.invalid");
    if (error.code === "RATE_LIMITED") return t("login.error.rateLimited");
  }
  return apiErrorText(error, t);
}

/**
 * /login: username + password, optional 2FA code, or a passkey
 * (docs/design.md "登录"). The 2FA field only appears once the server says
 * the account needs it (`two_factor_required`).
 */
export function LoginPage() {
  const { t } = useTranslation();
  const api = useApiClient();
  const navigate = useNavigate();

  const [username, setUsername] = useState("");
  const [password, setPassword] = useState("");
  const [code, setCode] = useState("");
  const [initCode, setInitCode] = useState("");
  const [showInitCode, setShowInitCode] = useState(false);
  const [twoFactor, setTwoFactor] = useState(false);
  const [busy, setBusy] = useState<"password" | "passkey" | null>(null);
  const [error, setError] = useState<string | null>(null);

  function finish(response: LoginResponse): void {
    if (response.status === "two_factor_required") {
      setTwoFactor(true);
      setCode("");
      return;
    }
    navigate("/app/monitor", { replace: true });
  }

  async function submitPassword(event: FormEvent): Promise<void> {
    event.preventDefault();
    setBusy("password");
    setError(null);
    try {
      const body: LoginRequest = { username, password };
      if (initCode.trim()) body.init_code = initCode.trim();
      if (twoFactor && code.trim()) body.code = code.trim();
      const response = await api.post<LoginResponse>("/api/v1/auth/login", body);
      finish(response);
    } catch (err) {
      if (err instanceof ApiError && err.code === "TWO_FACTOR_REQUIRED") {
        setTwoFactor(true);
        setCode("");
      } else {
        setError(loginErrorMessage(err, t));
      }
    } finally {
      setBusy(null);
    }
  }

  async function submitPasskey(): Promise<void> {
    setBusy("passkey");
    setError(null);
    try {
      finish(await authenticateWithPasskey(api));
    } catch (err) {
      // NotAllowedError: user dismissed the browser prompt — not an error.
      if (err instanceof DOMException && err.name === "NotAllowedError") {
        setError(t("login.error.passkeyCancelled"));
      } else if (err instanceof ApiError && err.code === "TWO_FACTOR_REQUIRED") {
        setTwoFactor(true);
      } else {
        setError(t("login.error.passkey"));
      }
    } finally {
      setBusy(null);
    }
  }

  return (
    <div className="relative flex h-full items-center justify-center p-4">
      {/* Same wallpaper as the desktop (public endpoints); the card floats
          on top, desktop-OS style. */}
      <div className="absolute inset-0 -z-10">
        <DesktopWallpaper />
      </div>
      <Card className="nui-anim-sheet nui-glass-strong w-full max-w-sm border-nui-border shadow-nui-floating">
        <CardHeader>
          <h1 className="text-sm font-semibold">{t("login.title")}</h1>
        </CardHeader>
        <CardBody className="space-y-4">
          <form className="space-y-3" onSubmit={(event) => void submitPassword(event)}>
            <label className="block space-y-1 text-xs">
              <span className="text-zinc-500">{t("login.username")}</span>
              <input
                type="text"
                name="username"
                autoComplete="username"
                required
                value={username}
                onChange={(event) => setUsername(event.target.value)}
                className="h-9 w-full rounded-md border border-zinc-200 bg-transparent px-2 text-sm outline-none focus:border-zinc-400 dark:border-zinc-700"
              />
            </label>
            <label className="block space-y-1 text-xs">
              <span className="text-zinc-500">{t("login.password")}</span>
              <input
                type="password"
                name="password"
                autoComplete="current-password"
                required
                value={password}
                onChange={(event) => setPassword(event.target.value)}
                className="h-9 w-full rounded-md border border-zinc-200 bg-transparent px-2 text-sm outline-none focus:border-zinc-400 dark:border-zinc-700"
              />
            </label>

            {!showInitCode ? (
              <button
                type="button"
                onClick={() => setShowInitCode(true)}
                className="text-xs text-zinc-500 underline-offset-2 hover:text-zinc-800 hover:underline dark:hover:text-zinc-200"
              >
                {t("login.initCodeToggle")}
              </button>
            ) : (
              <div className="space-y-1.5 rounded-md border border-zinc-200 p-2.5 dark:border-zinc-800">
                <p className="text-xs text-zinc-500">{t("login.initCodeHint")}</p>
                <label className="block space-y-1 text-xs">
                  <span className="text-zinc-500">{t("login.initCode")}</span>
                  <input
                    type="text"
                    name="init_code"
                    autoComplete="off"
                    spellCheck={false}
                    value={initCode}
                    onChange={(event) => setInitCode(event.target.value)}
                    placeholder={t("login.initCodePlaceholder")}
                    className="h-9 w-full rounded-md border border-zinc-200 bg-transparent px-2 font-mono text-sm outline-none focus:border-zinc-400 dark:border-zinc-700"
                  />
                </label>
              </div>
            )}

            {twoFactor && (
              <div className="space-y-1.5 rounded-md border border-zinc-200 p-2.5 dark:border-zinc-800">
                <p className="text-xs text-zinc-500">{t("login.totpHint")}</p>
                <label className="block space-y-1 text-xs">
                  <span className="text-zinc-500">{t("login.totp")}</span>
                  <input
                    type="text"
                    name="totp"
                    inputMode="numeric"
                    autoComplete="one-time-code"
                    autoFocus
                    value={code}
                    onChange={(event) => setCode(event.target.value)}
                    placeholder={t("login.totpPlaceholder")}
                    className="h-9 w-full rounded-md border border-zinc-200 bg-transparent px-2 font-mono text-sm tracking-widest outline-none focus:border-zinc-400 dark:border-zinc-700"
                  />
                </label>
              </div>
            )}

            {error && (
              <p role="alert" className="text-xs text-red-600">
                {error}
              </p>
            )}

            <Button type="submit" className="w-full" disabled={busy !== null}>
              {busy === "password" ? t("login.submitting") : t("login.submit")}
            </Button>
          </form>

          <div className="flex items-center gap-2 text-[10px] text-zinc-400">
            <hr className="flex-1 border-zinc-200 dark:border-zinc-800" />
            {t("login.or")}
            <hr className="flex-1 border-zinc-200 dark:border-zinc-800" />
          </div>

          <Button
            variant="secondary"
            className="w-full"
            disabled={busy !== null || !webAuthnSupported() || !webAuthnSecureContext()}
            title={
              !webAuthnSupported()
                ? t("login.passkeyUnsupported")
                : !webAuthnSecureContext()
                  ? t("login.passkeyInsecureContext")
                  : undefined
            }
            onClick={() => void submitPasskey()}
          >
            <Fingerprint size={16} strokeWidth={2} />
            {busy === "passkey" ? t("login.passkeyBusy") : t("login.passkey")}
          </Button>
        </CardBody>
      </Card>
    </div>
  );
}
