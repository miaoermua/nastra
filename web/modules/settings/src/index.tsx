import { useTranslation } from "react-i18next";
import { Card, CardBody, CardHeader } from "@nastra/ui";

/**
 * Placeholder so routing and the sidebar are complete. Settings will hold
 * module management, the Linux user mapping and allowed file directories
 * (docs/security.md), none of which exist on the server side yet.
 */
export function SettingsPage() {
  const { t } = useTranslation();
  return (
    <Card>
      <CardHeader>
        <h2 className="text-sm font-semibold">{t("settings.title")}</h2>
      </CardHeader>
      <CardBody>
        <p className="text-sm text-zinc-500">{t("settings.placeholder")}</p>
      </CardBody>
    </Card>
  );
}