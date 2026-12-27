use crate::docker::{DockerCli, DockerOutput, DockerResult, core::ArgBuilder, macros::docker_cmd};

docker_cmd! {
    pub struct ImagePushBuilder(image) = ["image", "push"], api, [run, into_command] {}
}

docker_cmd! {
    pub struct ImageRmBuilder(image) = ["image", "rm"], api, [run, into_command] {
        flag force = "--force";
    }
}

docker_cmd! {
    pub struct ImageTagBuilder(source, target) = ["image", "tag"], api, [run, into_command] {}
}

docker_cmd! {
    pub struct ImageHistoryBuilder(image) = ["image", "history"], api, [run, into_command] {}
}

pub struct ImageSaveBuilder<'a> {
    pub(crate) cli: &'a DockerCli,
    pub(crate) image: String,
    pub(crate) args: ArgBuilder,
}

impl<'a> ImageSaveBuilder<'a> {
    pub(crate) fn new(cli: &'a DockerCli, image: impl Into<String>) -> Self {
        Self {
            cli,
            image: image.into(),
            args: ArgBuilder::cmd(&["image", "save"]),
        }
    }
    pub async fn run(self) -> DockerResult<DockerOutput> {
        if self.args.api {
            let output = self
                .args
                .clone()
                .build()
                .windows(2)
                .find_map(|pair| (pair[0] == "--output").then(|| pair[1].clone()))
                .ok_or_else(|| {
                    std::io::Error::new(
                        std::io::ErrorKind::InvalidInput,
                        "API image save requires an output file",
                    )
                })?;
            let path = format!("/images/{}/get", crate::docker::api::encode_query_public(&self.image));
            let bytes = self
                .cli
                .api_bytes_request("GET", &path, None, "application/json")
                .await?;
            tokio::fs::write(output, bytes).await?;
            return Ok(DockerOutput {
                status: crate::exec::ExecExitStatus::Api(200),
                stdout: String::new(),
                stderr: String::new(),
            });
        }
        let mut a = self.args;
        a.push(&self.image);
        self.cli.execute(&a).await
    }
}
crate::impl_builder_opts!(ImageSaveBuilder);

docker_cmd! {
    impl ImageSaveBuilder {
        text output = "--output";
    }
}

pub struct ImageLoadBuilder<'a> {
    pub(crate) cli: &'a DockerCli,
    pub(crate) args: ArgBuilder,
}

impl<'a> ImageLoadBuilder<'a> {
    pub(crate) fn new(cli: &'a DockerCli) -> Self {
        Self {
            cli,
            args: ArgBuilder::cmd(&["image", "load"]),
        }
    }
    pub async fn run(self) -> DockerResult<DockerOutput> {
        if self.args.api {
            let input = self
                .args
                .clone()
                .build()
                .windows(2)
                .find_map(|pair| (pair[0] == "--input").then(|| pair[1].clone()))
                .ok_or_else(|| {
                    std::io::Error::new(std::io::ErrorKind::InvalidInput, "image load requires input file")
                })?;
            let data = tokio::fs::read(input).await?;
            let payload = self
                .cli
                .api_bytes_request("POST", "/images/load", Some(data), "application/x-tar")
                .await?;
            crate::docker::api::check_error_lines(&payload)?;
            return Ok(DockerOutput {
                status: crate::exec::ExecExitStatus::Api(200),
                stdout: String::from_utf8_lossy(&payload).into_owned(),
                stderr: String::new(),
            });
        }
        self.cli.execute(&self.args).await
    }
}
crate::impl_builder_opts!(ImageLoadBuilder);

docker_cmd! {
    impl ImageLoadBuilder {
        text input = "--input";
    }
}

pub struct ImageImportBuilder<'a> {
    pub(crate) cli: &'a DockerCli,
    pub(crate) source: String,
    pub(crate) args: ArgBuilder,
}

impl<'a> ImageImportBuilder<'a> {
    pub(crate) fn new(cli: &'a DockerCli, source: impl Into<String>) -> Self {
        Self {
            cli,
            source: source.into(),
            args: ArgBuilder::cmd(&["image", "import"]),
        }
    }
    pub async fn run(self) -> DockerResult<DockerOutput> {
        if self.args.api {
            let data = if self.source == "-" {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "API import requires a file or URL source",
                )
                .into());
            } else if self.source.starts_with("http://") || self.source.starts_with("https://") {
                None
            } else {
                Some(tokio::fs::read(&self.source).await?)
            };
            let mut path = if data.is_some() {
                "/images/create?fromSrc=-".to_string()
            } else {
                format!(
                    "/images/create?fromSrc={}",
                    crate::docker::api::encode_query_public(&self.source)
                )
            };
            let built = self.args.clone().build();
            if let Some(message) = built
                .windows(2)
                .find_map(|pair| (pair[0] == "--message").then_some(&pair[1]))
            {
                path.push_str("&message=");
                path.push_str(&crate::docker::api::encode_query_public(message));
            }
            let payload = self
                .cli
                .api_bytes_request("POST", &path, data, "application/x-tar")
                .await?;
            crate::docker::api::check_error_lines(&payload)?;
            return Ok(DockerOutput {
                status: crate::exec::ExecExitStatus::Api(200),
                stdout: String::from_utf8_lossy(&payload).into_owned(),
                stderr: String::new(),
            });
        }
        let mut a = self.args;
        a.push(&self.source);
        self.cli.execute(&a).await
    }
}
crate::impl_builder_opts!(ImageImportBuilder);

docker_cmd! {
    impl ImageImportBuilder {
        text message = "--message";
    }
}

// IntoCommand Impls
impl crate::exec::script::IntoCommand for ImageSaveBuilder<'_> {
    fn build_str(&self) -> String {
        let mut a = self.args.clone();
        a.push(&self.image);
        a.preview()
    }
}

impl crate::exec::script::IntoCommand for ImageLoadBuilder<'_> {
    fn build_str(&self) -> String {
        self.args.preview()
    }
}

impl crate::exec::script::IntoCommand for ImageImportBuilder<'_> {
    fn build_str(&self) -> String {
        let mut a = self.args.clone();
        a.push(&self.source);
        a.preview()
    }
}
