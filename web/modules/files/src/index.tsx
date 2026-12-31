import { useTranslation } from "react-i18next";
import { Card, CardBody, CardHeader } from "@nastra/ui";

/**
 * Placeholder so routing and the sidebar are complete. The real file browser
 * needs the admin-configured allowed-directory entries (docs/security.md);
 * with none configured it shows "unavailable", never a default open directory.
 */
export function FilesPage() {
  const { t } = useTranslation();
  return (
    <Card>
      <CardHeader>
        <h2 className="text-sm font-semibold">{t("files.title")}</h2>
      </CardHeader>
      <CardBody>
        <p className="text-sm text-zinc-500">{t("files.placeholder")}</p>
      </CardBody>
    </Card>
  );
}